// H1-1: Blocked Dense GEMM (512x512 f64, tile 32x32, 268.4M FLOPs)

fn gemm_blocked(n: usize, tile: usize) -> f64 {
    let mut a = Vec::with_capacity(n * n);
    let mut b = Vec::with_capacity(n * n);
    let mut c = vec![0.0_f64; n * n];

    for i in 0..(n * n) {
        if i % 3 == 0 {
            a.push(1.25);
        } else {
            a.push(0.25);
        }
        if i % 5 == 0 {
            b.push(1.0);
        } else {
            b.push(0.5);
        }
    }

    let mut ii = 0;
    while ii < n {
        let i_end = (ii + tile).min(n);
        let mut kk = 0;
        while kk < n {
            let k_end = (kk + tile).min(n);
            let mut jj = 0;
            while jj < n {
                let j_end = (jj + tile).min(n);
                let mut i = ii;
                while i < i_end {
                    let row_c = i * n;
                    let mut k = kk;
                    while k < k_end {
                        let aik = a[row_c + k];
                        let row_b = k * n;
                        let mut j = jj;
                        while j < j_end {
                            c[row_c + j] = c[row_c + j] + aik * b[row_b + j];
                            j += 1;
                        }
                        k += 1;
                    }
                    i += 1;
                }
                jj += tile;
            }
            kk += tile;
        }
        ii += tile;
    }

    let mut total = 0.0_f64;
    for idx in 0..(n * n) {
        total = total + c[idx];
    }
    total
}

fn main() {
    let res = gemm_blocked(512, 32);
    println!("{}", res);
}
