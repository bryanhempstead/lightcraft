// LightCraft's C ABI over OpenCV's stitching module (Apache-2.0): camera estimation and the
// graph-cut seam finder. See lc_opencv.h. Every exception is caught and turned into a code.
#include "lc_opencv.h"

#include <cmath>
#include <cstdio>
#include <cstring>
#include <vector>

#include <opencv2/core.hpp>
#include <opencv2/features.hpp>
#include <opencv2/stitching.hpp>
#include <opencv2/stitching/detail/camera.hpp>
#include <opencv2/stitching/detail/matchers.hpp>
#include <opencv2/stitching/detail/motion_estimators.hpp>
#include <opencv2/stitching/detail/seam_finders.hpp>

namespace {

// Match confidence (inliers / (8 + 0.3 matches)) a pair needs to link two photos. OpenCV's stitcher
// default is 1.0; a little below it keeps low-texture scenes (sky, water, smooth walls) connected.
const double kConf = 0.8;

void set_err(char *err, int errlen, const char *msg) {
  if (!err || errlen <= 0) return;
  std::snprintf(err, (size_t)errlen, "%s", msg ? msg : "");
}

// RMS distance (preview pixels) between each inlier match and the projection of its partner
// through the two cameras.
double reprojection_rms(const std::vector<cv::detail::ImageFeatures> &f, const std::vector<cv::detail::MatchesInfo> &pm,
                        const std::vector<cv::detail::CameraParams> &cams) {
  const int n = (int)f.size();
  double se = 0;
  size_t cnt = 0;
  for (int i = 0; i < n; i++) {
    for (int j = i + 1; j < n; j++) {
      const cv::detail::MatchesInfo &m = pm[(size_t)i * n + j];
      if (m.num_inliers < 1 || m.confidence <= kConf || m.inliers_mask.size() != m.matches.size()) continue;
      cv::Mat Ri, Rj, Ki, Kj;
      cams[i].R.convertTo(Ri, CV_64F);
      cams[j].R.convertTo(Rj, CV_64F);
      cams[i].K().convertTo(Ki, CV_64F);
      cams[j].K().convertTo(Kj, CV_64F);
      cv::Mat A = Rj.t() * Ri * Ki.inv();  // pixel of image i -> homogeneous pixel direction in j (before K_j)
      for (size_t k = 0; k < m.matches.size(); k++) {
        if (!m.inliers_mask[k]) continue;
        const cv::DMatch &d = m.matches[k];
        if (d.queryIdx < 0 || d.trainIdx < 0 || (size_t)d.queryIdx >= f[i].keypoints.size() || (size_t)d.trainIdx >= f[j].keypoints.size()) continue;
        cv::Point2f p = f[i].keypoints[d.queryIdx].pt, q = f[j].keypoints[d.trainIdx].pt;
        cv::Mat v = (cv::Mat_<double>(3, 1) << p.x, p.y, 1.0);
        cv::Mat c = A * v;  // direction in camera j
        double z = c.at<double>(2);
        if (z <= 1e-9) continue;
        cv::Mat u = Kj * c;
        double ux = u.at<double>(0) / u.at<double>(2), uy = u.at<double>(1) / u.at<double>(2);
        se += (ux - q.x) * (ux - q.x) + (uy - q.y) * (uy - q.y);
        cnt++;
      }
    }
  }
  return cnt ? std::sqrt(se / (double)cnt) : 0.0;
}

}  // namespace

extern "C" const char *lc_cv_version(void) { return CV_VERSION; }

extern "C" int lc_cv_estimate(int n, const uint8_t *const *gray, const int *w, const int *h, double *out, double *rms, char *err, int errlen) {
  try {
    using namespace cv;
    using namespace cv::detail;
    if (n < 2 || !gray || !w || !h || !out || !rms) return LC_CV_BAD_ARGUMENT;
    std::vector<Mat> imgs((size_t)n);
    for (int i = 0; i < n; i++) {
      if (!gray[i] || w[i] < 16 || h[i] < 16) return LC_CV_BAD_ARGUMENT;
      imgs[(size_t)i] = Mat(h[i], w[i], CV_8UC1, (void *)gray[i]);
    }
    for (int i = 0; i < n * LC_CV_CAM_STRIDE; i++) out[i] = 0.0;
    rms[0] = rms[1] = 0.0;

    Ptr<Feature2D> finder = SIFT::create(2000, 3, 0.01);
    std::vector<ImageFeatures> features;
    computeImageFeatures(finder, imgs, features);
    for (int i = 0; i < n; i++) features[(size_t)i].img_idx = i;

    Ptr<FeaturesMatcher> matcher = makePtr<BestOf2NearestMatcher>(false, 0.25f);
    std::vector<MatchesInfo> pm;
    (*matcher)(features, pm);
    matcher->collectGarbage();

    std::vector<int> idx = leaveBiggestComponent(features, pm, kConf);
    if (idx.size() < 2) {
      set_err(err, errlen, "the photos don't overlap enough to be stitched");
      return LC_CV_NO_OVERLAP;
    }

    std::vector<CameraParams> cams;
    HomographyBasedEstimator estimator;
    if (!estimator(features, pm, cams) || cams.size() != idx.size()) {
      set_err(err, errlen, "OpenCV could not estimate the initial cameras");
      return LC_CV_FAILED;
    }
    for (auto &c : cams) {
      Mat R;
      c.R.convertTo(R, CV_32F);
      c.R = R;
    }
    rms[0] = reprojection_rms(features, pm, cams);

    Ptr<BundleAdjusterBase> adjuster = makePtr<BundleAdjusterRay>();
    adjuster->setConfThresh(kConf);
    Mat_<uchar> mask = Mat_<uchar>::zeros(3, 3);
    mask(0, 0) = 1;  // refine the focal length only (square pixels, centred principal point)
    adjuster->setRefinementMask(mask);
    if (!(*adjuster)(features, pm, cams)) {
      set_err(err, errlen, "OpenCV bundle adjustment did not converge");
      return LC_CV_FAILED;
    }

    std::vector<Mat> rmats;
    for (auto &c : cams) {
      Mat R;
      c.R.convertTo(R, CV_32F);
      rmats.push_back(R);
    }
    waveCorrect(rmats, autoDetectWaveCorrectKind(rmats));
    for (size_t k = 0; k < cams.size(); k++) rmats[k].copyTo(cams[k].R);
    rms[1] = reprojection_rms(features, pm, cams);

    for (size_t k = 0; k < idx.size(); k++) {
      const int i = idx[k];
      if (i < 0 || i >= n) return LC_CV_FAILED;
      double *o = out + (size_t)i * LC_CV_CAM_STRIDE;
      const CameraParams &c = cams[k];
      Mat R;
      c.R.convertTo(R, CV_64F);
      if (R.rows != 3 || R.cols != 3) return LC_CV_FAILED;
      o[0] = 1.0;
      o[1] = c.focal;
      o[2] = c.ppx;
      o[3] = c.ppy;
      for (int r = 0; r < 3; r++)
        for (int q = 0; q < 3; q++) o[4 + r * 3 + q] = R.at<double>(r, q);
    }
    return LC_CV_OK;
  } catch (const std::exception &e) {
    set_err(err, errlen, e.what());
    return LC_CV_EXCEPTION;
  } catch (...) {
    set_err(err, errlen, "unknown C++ exception");
    return LC_CV_EXCEPTION;
  }
}

extern "C" int lc_cv_seams(int n, const float *const *rgb, const uint8_t *const *mask, const int *w, const int *h, const int *cx, const int *cy,
                           uint8_t *const *out_mask, char *err, int errlen) {
  try {
    using namespace cv;
    using namespace cv::detail;
    if (n < 1 || !rgb || !mask || !w || !h || !cx || !cy || !out_mask) return LC_CV_BAD_ARGUMENT;
    std::vector<UMat> src((size_t)n), masks((size_t)n);
    std::vector<Point> corners((size_t)n);
    for (int i = 0; i < n; i++) {
      if (!rgb[i] || !mask[i] || !out_mask[i] || w[i] < 1 || h[i] < 1) return LC_CV_BAD_ARGUMENT;
      Mat(h[i], w[i], CV_32FC3, (void *)rgb[i]).copyTo(src[(size_t)i]);
      Mat(h[i], w[i], CV_8UC1, (void *)mask[i]).copyTo(masks[(size_t)i]);
      corners[(size_t)i] = Point(cx[i], cy[i]);
    }
    GraphCutSeamFinder finder(GraphCutSeamFinder::COST_COLOR);
    finder.find(src, corners, masks);
    for (int i = 0; i < n; i++) {
      Mat m = masks[(size_t)i].getMat(ACCESS_READ);
      if (m.rows != h[i] || m.cols != w[i] || m.type() != CV_8UC1) return LC_CV_FAILED;
      for (int y = 0; y < h[i]; y++) std::memcpy(out_mask[i] + (size_t)y * (size_t)w[i], m.ptr<uint8_t>(y), (size_t)w[i]);
    }
    return LC_CV_OK;
  } catch (const std::exception &e) {
    set_err(err, errlen, e.what());
    return LC_CV_EXCEPTION;
  } catch (...) {
    set_err(err, errlen, "unknown C++ exception");
    return LC_CV_EXCEPTION;
  }
}
