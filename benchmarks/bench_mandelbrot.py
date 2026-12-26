# Mandelbrot Escape-Time Grid (400x400, max 100 iterations)

def mandelbrot_checksum(size: int, max_iter: int) -> int:
    total_iters = 0
    d_ci = 2.4 / 400.0
    d_cr = 3.0 / 400.0
    ci = -1.2
    for _py in range(size):
        cr = -2.0
        for _px in range(size):
            zr = 0.0
            zi = 0.0
            it = 0
            while it < max_iter:
                zr2 = zr * zr
                zi2 = zi * zi
                if zr2 + zi2 > 4.0:
                    break
                zi = 2.0 * zr * zi + ci
                zr = zr2 - zi2 + cr
                it += 1
            total_iters += it
            cr = cr + d_cr
        ci = ci + d_ci
    return total_iters

if __name__ == "__main__":
    res = mandelbrot_checksum(400, 100)
    print(res)
