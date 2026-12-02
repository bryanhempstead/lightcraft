//! The model-free pieces of [`crate::sface`] and [`crate::expression`], built on every target (the models
//! themselves are native-only), so code that only reads saved scores and embeddings also compiles for the web.

/// SFace embedding length.
pub const DIM: usize = 128;

/// The expression model's classes, in its output order.
pub const LABELS: [&str; 7] = ["angry", "disgust", "fearful", "happy", "neutral", "sad", "surprised"];
pub const ANGRY: usize = 0;
pub const DISGUST: usize = 1;
pub const FEARFUL: usize = 2;
pub const HAPPY: usize = 3;
pub const NEUTRAL: usize = 4;
pub const SAD: usize = 5;
pub const SURPRISED: usize = 6;

/// `v` scaled to unit length (zeros stay zeros).
pub fn normalize(mut v: Vec<f32>) -> Vec<f32> {
    let n = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    if n > 0.0 && n.is_finite() {
        for x in &mut v {
            *x /= n;
        }
    }
    v
}

/// Cosine similarity of two unit-length embeddings.
pub fn cosine(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}
