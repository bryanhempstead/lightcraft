// Element-wise kernels (one thread per pixel, 1-D on a 2-D grid). Bindings: a, b, c (inputs), dst.
// P[0] = pixel count; further parameters per kernel. Each mirrors a CPU expression in
// `lightcraft_pipeline::local` (named in the comment).

fn rgb_a(i: u32) -> vec3<f32> {
    return vec3<f32>(a[3u * i], a[3u * i + 1u], a[3u * i + 2u]);
}

fn put_rgb(i: u32, v: vec3<f32>) {
    dst[3u * i] = v.x;
    dst[3u * i + 1u] = v.y;
    dst[3u * i + 2u] = v.z;
}

// `log_lum` of an RGB image.
@compute @workgroup_size(256)
fn log_lum_k(@builtin(global_invocation_id) g: vec3<u32>, @builtin(num_workgroups) nw: vec3<u32>) {
    let i = lin_index(g, nw);
    if (i >= pu(0u)) {
        return;
    }
    dst[i] = log_lum(rgb_a(i));
}

// `dark_of`: the dark channel (dehaze).
@compute @workgroup_size(256)
fn dark_k(@builtin(global_invocation_id) g: vec3<u32>, @builtin(num_workgroups) nw: vec3<u32>) {
    let i = lin_index(g, nw);
    if (i >= pu(0u)) {
        return;
    }
    let c = rgb_a(i);
    dst[i] = min(min(c.x, c.y), c.z);
}

// Guided filter input pair (p, p²).
@compute @workgroup_size(256)
fn guided_pre(@builtin(global_invocation_id) g: vec3<u32>, @builtin(num_workgroups) nw: vec3<u32>) {
    let i = lin_index(g, nw);
    if (i >= pu(0u)) {
        return;
    }
    let p = a[i];
    dst[2u * i] = p;
    dst[2u * i + 1u] = p * p;
}

// Guided filter coefficients (a, b) from blurred (mean, corr). P[1] = eps.
@compute @workgroup_size(256)
fn guided_ab(@builtin(global_invocation_id) g: vec3<u32>, @builtin(num_workgroups) nw: vec3<u32>) {
    let i = lin_index(g, nw);
    if (i >= pu(0u)) {
        return;
    }
    let m = a[2u * i];
    let c = a[2u * i + 1u];
    let v = max(c - m * m, 0.0);
    let k = v / (v + pf(1u));
    dst[2u * i] = k;
    dst[2u * i + 1u] = m - k * m;
}

// `q = a·p + b` (a: p, b: interleaved blurred coefficients).
@compute @workgroup_size(256)
fn guided_apply(@builtin(global_invocation_id) g: vec3<u32>, @builtin(num_workgroups) nw: vec3<u32>) {
    let i = lin_index(g, nw);
    if (i >= pu(0u)) {
        return;
    }
    dst[i] = b[2u * i] * a[i] + b[2u * i + 1u];
}

// Cross guided filter (`masks::guided_cross`), a: guide, b: input. P[1] = 0: (guide, input);
// 1: (guide·input, guide²).
@compute @workgroup_size(256)
fn xguided_pre(@builtin(global_invocation_id) g: vec3<u32>, @builtin(num_workgroups) nw: vec3<u32>) {
    let i = lin_index(g, nw);
    if (i >= pu(0u)) {
        return;
    }
    let gi = a[i];
    let p = b[i];
    if (pu(1u) == 0u) {
        dst[2u * i] = gi;
        dst[2u * i + 1u] = p;
    } else {
        dst[2u * i] = gi * p;
        dst[2u * i + 1u] = gi * gi;
    }
}

// Coefficients (a, b) from blurred means (a: guide, input) and correlations (b: guide·input,
// guide²). P[1] = eps.
@compute @workgroup_size(256)
fn xguided_ab(@builtin(global_invocation_id) g: vec3<u32>, @builtin(num_workgroups) nw: vec3<u32>) {
    let i = lin_index(g, nw);
    if (i >= pu(0u)) {
        return;
    }
    let mi = a[2u * i];
    let mp = a[2u * i + 1u];
    let v = max(b[2u * i + 1u] - mi * mi, 0.0);
    let k = (b[2u * i] - mi * mp) / (v + pf(1u));
    dst[2u * i] = k;
    dst[2u * i + 1u] = mp - k * mi;
}

// `max(p, clamp(a·guide + b, 0, 1))` (a: guide, b: blurred coefficients, c: the input p).
@compute @workgroup_size(256)
fn xguided_apply(@builtin(global_invocation_id) g: vec3<u32>, @builtin(num_workgroups) nw: vec3<u32>) {
    let i = lin_index(g, nw);
    if (i >= pu(0u)) {
        return;
    }
    dst[i] = max(c[i], clamp(b[2u * i] * a[i] + b[2u * i + 1u], 0.0, 1.0));
}

// White balance: 3×3 matrix (P[1] = has matrix, P[2..11] row-major), clamped at 0.
@compute @workgroup_size(256)
fn wb_k(@builtin(global_invocation_id) g: vec3<u32>, @builtin(num_workgroups) nw: vec3<u32>) {
    let i = lin_index(g, nw);
    if (i >= pu(0u)) {
        return;
    }
    var c = rgb_a(i);
    if (pu(1u) != 0u) {
        c = vec3<f32>(
            pf(2u) * c.x + pf(3u) * c.y + pf(4u) * c.z,
            pf(5u) * c.x + pf(6u) * c.y + pf(7u) * c.z,
            pf(8u) * c.x + pf(9u) * c.y + pf(10u) * c.z,
        );
    }
    put_rgb(i, max(c * 1.0, vec3<f32>(0.0)));
}

// Luminance NR: scale by 2^((f − l)·k) (a: image, b: log luminance l, c: filtered f). P[1] = k.
@compute @workgroup_size(256)
fn nr_lum(@builtin(global_invocation_id) g: vec3<u32>, @builtin(num_workgroups) nw: vec3<u32>) {
    let i = lin_index(g, nw);
    if (i >= pu(0u)) {
        return;
    }
    let d = (c[i] - b[i]) * pf(1u);
    put_rgb(i, rgb_a(i) * exp2(d));
}

// Chromaticity rgb / Y.
@compute @workgroup_size(256)
fn chroma_k(@builtin(global_invocation_id) g: vec3<u32>, @builtin(num_workgroups) nw: vec3<u32>) {
    let i = lin_index(g, nw);
    if (i >= pu(0u)) {
        return;
    }
    let c0 = rgb_a(i);
    let y = max(lum2020(c0), 1e-6);
    put_rgb(i, vec3<f32>(c0.x / y, c0.y / y, c0.z / y));
}

// Colour NR (`local::denoise`). The dark band's share of a pixel of luminance y (`local::dark_member`); P[lo], P[hi].
fn dark_member(y: f32, lo: f32, hi: f32) -> f32 {
    let x = clamp((y - lo) / (hi - lo), 0.0, 1.0);
    return 1.0 - x * x * (3.0 - 2.0 * x);
}

// The dark band's share m of each pixel (a: image). P[1] = lo, P[2] = hi.
@compute @workgroup_size(256)
fn nrc_m(@builtin(global_invocation_id) g: vec3<u32>, @builtin(num_workgroups) nw: vec3<u32>) {
    let i = lin_index(g, nw);
    if (i >= pu(0u)) {
        return;
    }
    dst[i] = dark_member(max(lum2020(rgb_a(i)), 0.0), pf(1u), pf(2u));
}

// min(Y, hi): the luminance weight of the noise measure (a: image). P[1] = hi.
@compute @workgroup_size(256)
fn nrc_wq(@builtin(global_invocation_id) g: vec3<u32>, @builtin(num_workgroups) nw: vec3<u32>) {
    let i = lin_index(g, nw);
    if (i >= pu(0u)) {
        return;
    }
    dst[i] = min(max(lum2020(rgb_a(i)), 0.0), pf(1u));
}

// (rgb·m, Y·m) of the image in 4 channels (a: image). P[1] = lo, P[2] = hi.
@compute @workgroup_size(256)
fn nrc_pack_d(@builtin(global_invocation_id) g: vec3<u32>, @builtin(num_workgroups) nw: vec3<u32>) {
    let i = lin_index(g, nw);
    if (i >= pu(0u)) {
        return;
    }
    let c = rgb_a(i);
    let y = max(lum2020(c), 0.0);
    let m = dark_member(y, pf(1u), pf(2u));
    dst[4u * i] = c.x * m;
    dst[4u * i + 1u] = c.y * m;
    dst[4u * i + 2u] = c.z * m;
    dst[4u * i + 3u] = y * m;
}

// ((1−m)·rgb/Y, 1−m) of the image in 4 channels (a: image). P[1] = lo, P[2] = hi, P[3] = Y floor.
@compute @workgroup_size(256)
fn nrc_pack_l(@builtin(global_invocation_id) g: vec3<u32>, @builtin(num_workgroups) nw: vec3<u32>) {
    let i = lin_index(g, nw);
    if (i >= pu(0u)) {
        return;
    }
    let c = rgb_a(i);
    let y = max(lum2020(c), 0.0);
    let w = 1.0 - dark_member(y, pf(1u), pf(2u));
    let k = w / max(y, pf(3u));
    dst[4u * i] = c.x * k;
    dst[4u * i + 1u] = c.y * k;
    dst[4u * i + 2u] = c.z * k;
    dst[4u * i + 3u] = w;
}

// Band-by-band blurred chromaticity (`local::chroma_blur`). a: blurred (rgb·m, Y·m), b: blurred ((1−m)·rgb/Y, 1−m),
// c: each pixel's own dark share. P[1] = Y floor, P[2] = band floor.
@compute @workgroup_size(256)
fn nrc_cb(@builtin(global_invocation_id) g: vec3<u32>, @builtin(num_workgroups) nw: vec3<u32>) {
    let i = lin_index(g, nw);
    if (i >= pu(0u)) {
        return;
    }
    let cd = vec3<f32>(a[4u * i], a[4u * i + 1u], a[4u * i + 2u]);
    let dd = a[4u * i + 3u];
    let cl = vec3<f32>(b[4u * i], b[4u * i + 1u], b[4u * i + 2u]);
    let dl = b[4u * i + 3u];
    let k = c[i];
    var wd = 0.0;
    if (dd > pf(1u)) {
        wd = k;
    }
    var wl = 0.0;
    if (dl > pf(2u)) {
        wl = 1.0 - k;
    }
    let norm = max(wd + wl, 1e-6);
    put_rgb(i, cd * (wd / norm / max(dd, pf(1u))) + cl * (wl / norm / max(dl, pf(2u))));
}

// min(Y, hi) · |rgb/Y − cb|² (a: image, b: cb). P[1] = Y floor, P[2] = hi.
@compute @workgroup_size(256)
fn nrc_q(@builtin(global_invocation_id) g: vec3<u32>, @builtin(num_workgroups) nw: vec3<u32>) {
    let i = lin_index(g, nw);
    if (i >= pu(0u)) {
        return;
    }
    let c = rgb_a(i);
    let yl = max(lum2020(c), 0.0);
    let cb = vec3<f32>(b[3u * i], b[3u * i + 1u], b[3u * i + 2u]);
    let d = c / max(yl, pf(1u)) - cb;
    dst[i] = min(yl, pf(2u)) * dot(d, d);
}

// Spread of the chromaticity: sqrt(G(q) / G(min(Y, hi))) (a: blurred q, b: blurred weights). P[1] = Y floor.
@compute @workgroup_size(256)
fn nrc_nu(@builtin(global_invocation_id) g: vec3<u32>, @builtin(num_workgroups) nw: vec3<u32>) {
    let i = lin_index(g, nw);
    if (i >= pu(0u)) {
        return;
    }
    dst[i] = sqrt(max(a[i] / max(b[i], pf(1u)), 0.0));
}

// cb (rgb) and nu in one 4-channel buffer (a: cb, b: nu).
@compute @workgroup_size(256)
fn nrc_pack(@builtin(global_invocation_id) g: vec3<u32>, @builtin(num_workgroups) nw: vec3<u32>) {
    let i = lin_index(g, nw);
    if (i >= pu(0u)) {
        return;
    }
    dst[4u * i] = a[3u * i];
    dst[4u * i + 1u] = a[3u * i + 1u];
    dst[4u * i + 2u] = a[3u * i + 2u];
    dst[4u * i + 3u] = b[i];
}

// Colour NR with one blur: p + (cb·Y − p)·t (a: image, b: cb). P[1] = t.
@compute @workgroup_size(256)
fn nrc_apply0(@builtin(global_invocation_id) g: vec3<u32>, @builtin(num_workgroups) nw: vec3<u32>) {
    let i = lin_index(g, nw);
    if (i >= pu(0u)) {
        return;
    }
    let p = rgb_a(i);
    let yl = max(lum2020(p), 0.0);
    let cb = vec3<f32>(b[3u * i], b[3u * i + 1u], b[3u * i + 2u]);
    put_rgb(i, max(p + (cb * yl - p) * pf(1u), vec3<f32>(0.0)));
}

// Colour NR with the wide blur where the chromaticity is noisy (a: image, b: cb and nu packed, c: the wide cb and
// the mean luminance round the pixel packed, 4 channels). P[1] = t, P[2] = lo, P[3] = hi (`NrColor::weight`),
// P[4] = gray, P[5] = NR_GRAY_LO, P[6] = NR_GRAY_HI, P[7] = NR_BRIGHT_LO, P[8] = NR_BRIGHT_HI, P[9] = NR_GRAY_NU_LO,
// P[10] = NR_GRAY_NU_HI.
@compute @workgroup_size(256)
fn nrc_apply(@builtin(global_invocation_id) g: vec3<u32>, @builtin(num_workgroups) nw: vec3<u32>) {
    let i = lin_index(g, nw);
    if (i >= pu(0u)) {
        return;
    }
    let p = rgb_a(i);
    let yl = max(lum2020(p), 0.0);
    let c1 = vec3<f32>(b[4u * i], b[4u * i + 1u], b[4u * i + 2u]);
    let nu = b[4u * i + 3u];
    let c2 = vec3<f32>(c[4u * i], c[4u * i + 1u], c[4u * i + 2u]);
    let x = clamp((nu - pf(2u)) / max(pf(3u) - pf(2u), 1e-6), 0.0, 1.0);
    // in a noisy window a bright pixel is left alone
    let r = x * x * (3.0 - 2.0 * x);
    let dim = dark_member(yl, pf(7u), pf(8u));
    let k = r * dim;
    var cb = c1 + (c2 - c1) * k;
    if (pf(4u) > 0.0) {
        // `mono.`: a quiet, noisy neighbourhood (mean luminance c.w) is pulled to neutral grey
        let gr = pf(4u) * k * (1.0 - dark_member(nu, pf(9u), pf(10u))) * dark_member(c[4u * i + 3u], pf(5u), pf(6u));
        cb = cb + (vec3<f32>(1.0) - cb) * gr;
    }
    let t0 = pf(1u) * (1.0 - r * (1.0 - dim));
    let t = t0 + (1.0 - t0) * k;
    put_rgb(i, max(p + (cb * yl - p) * t, vec3<f32>(0.0)));
}

// Every P[1]-th value of `a` (airlight sampling). P[0] = output count.
@compute @workgroup_size(256)
fn subsample(@builtin(global_invocation_id) g: vec3<u32>, @builtin(num_workgroups) nw: vec3<u32>) {
    let i = lin_index(g, nw);
    if (i >= pu(0u)) {
        return;
    }
    dst[i] = a[i * pu(1u)];
}

// `redeye::eye_pixel` (a: image). P[1] = width, P[2] = eye count, then EYE_WORDS per eye:
// cx, cy, r, darken, pet, has catchlight, catchlight x, y, r (output pixels).
@compute @workgroup_size(256)
fn redeye_k(@builtin(global_invocation_id) g: vec3<u32>, @builtin(num_workgroups) nw: vec3<u32>) {
    let i = lin_index(g, nw);
    if (i >= pu(0u)) {
        return;
    }
    let w = pu(1u);
    let x = f32(i % w) + 0.5;
    let y = f32(i / w) + 0.5;
    var c = rgb_a(i);
    for (var e = 0u; e < pu(2u); e++) {
        let o = 3u + e * EYE_WORDS;
        let ex = x - pf(o);
        let ey = y - pf(o + 1u);
        let d = sqrt(ex * ex + ey * ey) / pf(o + 2u);
        var m = 1.0 - sstep(1.0, 1.35, d);
        if (pf(o + 4u) != 0.0) {
            m = 1.0 - sstep(0.95, 1.2, d);
        }
        let darken = pf(o + 3u);
        if (m > 0.0) {
            if (pf(o + 4u) != 0.0) {
                let k = min(lum2020(c), 0.04) * (1.0 - 0.85 * darken);
                c = c + (vec3<f32>(k) - c) * m;
            } else {
                let red = (c.x - max(c.y, c.z)) / max(c.x, 1e-6);
                let a = m * sstep(0.25, 0.5, red);
                let n = 0.5 * (c.y + c.z) * (1.0 - 0.9 * darken);
                c = c + (vec3<f32>(n) - c) * a;
            }
        }
        if (pf(o + 5u) != 0.0) {
            let lx = x - pf(o + 6u);
            let ly = y - pf(o + 7u);
            let dc = sqrt(lx * lx + ly * ly) / pf(o + 8u);
            let mc = 1.0 - sstep(0.5, 1.0, dc);
            if (mc > 0.0) {
                c = c + (vec3<f32>(0.9) - c) * mc;
            }
        }
    }
    put_rgb(i, c);
}
