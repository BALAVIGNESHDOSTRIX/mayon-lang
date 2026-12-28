// H1-4: N-Body Gravitational Simulation (500 bodies x 200 steps, SoA, native sqrt)

fn run_nbody(n: usize, steps: usize) -> f64 {
    let mut px = Vec::with_capacity(n);
    let mut py = Vec::with_capacity(n);
    let mut pz = Vec::with_capacity(n);
    let mut vx = Vec::with_capacity(n);
    let mut vy = Vec::with_capacity(n);
    let mut vz = Vec::with_capacity(n);
    let mut mass = Vec::with_capacity(n);

    let mut s = 0.1234567_f64;
    for _ in 0..n {
        s = s * 1.6180339;
        if s >= 1.0 {
            s = s - 1.0;
        }
        px.push((s - 0.5) * 10.0);
        s = s * 1.7320508;
        if s >= 1.0 {
            s = s - 1.0;
        }
        py.push((s - 0.5) * 10.0);
        s = s * 1.4142135;
        if s >= 1.0 {
            s = s - 1.0;
        }
        pz.push((s - 0.5) * 10.0);
        vx.push((s - 0.5) * 0.1);
        vy.push((0.5 - s) * 0.1);
        vz.push((s - 0.25) * 0.05);
        mass.push(0.5 + s);
    }

    let dt = 0.01_f64;
    let softening = 0.0001_f64;

    for _ in 0..steps {
        for i in 0..n {
            let pxi = px[i];
            let pyi = py[i];
            let pzi = pz[i];
            let mi = mass[i];
            let mut vxi = vx[i];
            let mut vyi = vy[i];
            let mut vzi = vz[i];

            let mut j = i + 1;
            while j < n {
                let dx = pxi - px[j];
                let dy = pyi - py[j];
                let dz = pzi - pz[j];
                let dist2 = dx * dx + dy * dy + dz * dz + softening;
                let dist = dist2.sqrt();
                let mag = dt / (dist2 * dist);
                let mj = mass[j];

                vxi = vxi - dx * mj * mag;
                vyi = vyi - dy * mj * mag;
                vzi = vzi - dz * mj * mag;

                vx[j] = vx[j] + dx * mi * mag;
                vy[j] = vy[j] + dy * mi * mag;
                vz[j] = vz[j] + dz * mi * mag;
                j += 1;
            }

            vx[i] = vxi;
            vy[i] = vyi;
            vz[i] = vzi;
        }

        for i in 0..n {
            px[i] = px[i] + vx[i] * dt;
            py[i] = py[i] + vy[i] * dt;
            pz[i] = pz[i] + vz[i] * dt;
        }
    }

    let mut energy = 0.0_f64;
    for i in 0..n {
        let v2 = vx[i] * vx[i] + vy[i] * vy[i] + vz[i] * vz[i];
        energy = energy + 0.5 * mass[i] * v2;
        let mut j = i + 1;
        while j < n {
            let dx = px[i] - px[j];
            let dy = py[i] - py[j];
            let dz = pz[i] - pz[j];
            let dist2 = dx * dx + dy * dy + dz * dz + softening;
            let dist = dist2.sqrt();
            energy = energy - (mass[i] * mass[j]) / dist;
            j += 1;
        }
    }

    energy
}

fn main() {
    let res = run_nbody(500, 200);
    println!("{}", res);
}
