//! Run with cargo test --release --lib qad::tests::cost -- --ignored --nocapture.
use crate::qad::{Adjoint, gradient_reverse};
#[test]
#[ignore = "manual timing probe"]
fn synthetic_book() {
    let inputs = [1.001_f64; 64];
    let mut times = Vec::new();
    for _ in 0..7 {
        let start = std::time::Instant::now();
        for _ in 0..500 {
            std::hint::black_box(gradient_reverse(std::hint::black_box(&inputs), |x| {
                x.iter().cycle().take(512).fold(x[0], |s, &p| s * p + p)
            }));
        }
        times.push(start.elapsed());
    }
    times.sort();
    println!(
        "handle={} bytes, 500 book gradients {:?} median",
        size_of::<Adjoint<f64>>(),
        times[3]
    );
}
