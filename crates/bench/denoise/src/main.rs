// raw mono f32le 48 kHz in, filtered out (no delay compensation); prints per-frame time percentiles.
use nnnoiseless::DenoiseState;
use std::{env::args, fs, time::Instant};

fn main() {
    let a: Vec<String> = args().collect();
    let x: Vec<f32> = fs::read(&a[1]).unwrap().chunks_exact(4).map(|b| f32::from_le_bytes(b.try_into().unwrap())).collect();
    let mut state = DenoiseState::new();
    let (mut out, mut times) = (Vec::new(), Vec::new());
    let mut y = [0.0; 480];
    for c in x.chunks_exact(480) {
        let c: Vec<f32> = c.iter().map(|s| s * 32768.0).collect();
        let t = Instant::now();
        state.process_frame(&mut y, &c);
        times.push(t.elapsed().as_nanos() as f64 / 1000.0);
        out.extend(y.iter().flat_map(|s| (s / 32768.0).to_le_bytes()));
    }
    fs::write(&a[2], out).unwrap();
    times.sort_by(f64::total_cmp);
    println!("{} {} {}", times.len(), times[times.len() / 2], times[times.len() * 99 / 100]);
}
