/* LightCraft's C ABI over OpenCV's stitching module (crates/opencv-sys). Every entry point catches
 * every C++ exception and reports it as an error code; nothing here throws across the ABI. */
#pragma once
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define LC_CV_OK 0
#define LC_CV_BAD_ARGUMENT 1
#define LC_CV_EXCEPTION 2
#define LC_CV_NO_OVERLAP 3
#define LC_CV_FAILED 4

/* Values per image written by lc_cv_estimate: used (0/1), focal, ppx, ppy, then R row-major (R maps
 * image pixels to world rays: ray = R * K^-1 * (x, y, 1)), in the preview's pixels. */
#define LC_CV_CAM_STRIDE 13

/* OpenCV's version string (static). */
const char *lc_cv_version(void);

/* Camera estimation on `n` grey 8-bit previews (`gray[i]` is w[i] x h[i], rows tightly packed):
 * SIFT features, best-of-2 matching, biggest connected component, homography-based initial
 * cameras, ray bundle adjustment of the focal lengths, wave correction (straightens the horizon).
 * `out` holds n * LC_CV_CAM_STRIDE doubles; `rms` two doubles (reprojection RMS in preview pixels
 * before / after bundle adjustment). On failure `err` holds a NUL-terminated message. */
int lc_cv_estimate(int n, const uint8_t *const *gray, const int *w, const int *h, double *out, double *rms, char *err, int errlen);

/* Graph-cut seams between `n` already warped tiles (`rgb[i]`: w x h x 3 floats, 0..255; `mask[i]`:
 * w x h bytes, 255 = covered) placed at integer canvas corners (cx[i], cy[i]). `out_mask[i]`
 * (w x h bytes) receives the part of the tile that image keeps (255) once the seams are cut. */
int lc_cv_seams(int n, const float *const *rgb, const uint8_t *const *mask, const int *w, const int *h, const int *cx, const int *cy,
                uint8_t *const *out_mask, char *err, int errlen);

#ifdef __cplusplus
}
#endif
