// H1-2: Parallel Mandelbrot (2048x2048, max 500 iters, 8 threads)

use std::thread;

fn mandelbrot_band(band: i64) -> i64 {
    let size = 2048;
    let max_iter = 500;
    let rows_per_band = 256;
    let d_ci = 2.4 / 2048.0;
    let d_cr = 3.0 / 2048.0;

    let mut ci = -1.2;
    let skip_rows = band * rows_per_band;
    for _ in 0..skip_rows {
        ci = ci + d_ci;
    }

    let mut total_iters: i64 = 0;
    for _py in 0..rows_per_band {
        let mut cr = -2.0;
        for _px in 0..size {
            let mut zr = 0.0;
            let mut zi = 0.0;
            let mut iter = 0;
            while iter < max_iter {
                let zr2 = zr * zr;
                let zi2 = zi * zi;
                if zr2 + zi2 > 4.0 {
                    break;
                }
                zi = 2.0 * zr * zi + ci;
                zr = zr2 - zi2 + cr;
                iter += 1;
            }
            total_iters += iter;
            cr = cr + d_cr;
        }
        ci = ci + d_ci;
    }
    total_iters
}

fn main() {
    let handles: Vec<_> = (0..8)
        .map(|band| thread::spawn(move || mandelbrot_band(band)))
        .collect();
    let mut total: i64 = 0;
    for h in handles {
        total += h.join().unwrap();
    }
    println!("{}", total);
}
