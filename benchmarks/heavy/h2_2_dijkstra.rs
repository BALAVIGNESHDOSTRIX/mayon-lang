// H2-2: Dijkstra Shortest Path (100,000 nodes, 1,000,000 weighted edges)

fn dijkstra(n: usize, deg: usize) -> i64 {
    let total_edges = n * deg;
    let mut to = Vec::with_capacity(total_edges);
    let mut wt = Vec::with_capacity(total_edges);
    let mut seed: i64 = 1234567;
    let n_i64 = n as i64;
    for _ in 0..total_edges {
        seed = (seed * 1103515245 + 12345) % 2147483647;
        to.push((seed % n_i64) as usize);
        wt.push((seed / 100000) % 1000 + 1);
    }

    let inf: i64 = 1_000_000_000_000_000;
    let mut dist = vec![inf; n];
    dist[0] = 0;

    let mut heap_d: Vec<i64> = Vec::with_capacity(n * 2);
    let mut heap_u: Vec<usize> = Vec::with_capacity(n * 2);
    heap_d.push(0);
    heap_u.push(0);
    let mut heap_len: usize = 1;

    while heap_len > 0 {
        let d = heap_d[0];
        let u = heap_u[0];
        heap_len -= 1;
        if heap_len > 0 {
            heap_d[0] = heap_d[heap_len];
            heap_u[0] = heap_u[heap_len];
            let mut idx = 0;
            loop {
                let left = idx * 2 + 1;
                if left >= heap_len {
                    break;
                }
                let mut smallest = left;
                let right = left + 1;
                if right < heap_len && heap_d[right] < heap_d[left] {
                    smallest = right;
                }
                if heap_d[smallest] < heap_d[idx] {
                    heap_d.swap(idx, smallest);
                    heap_u.swap(idx, smallest);
                    idx = smallest;
                } else {
                    break;
                }
            }
        }

        if d > dist[u] {
            continue;
        }

        let base = u * deg;
        for e in 0..deg {
            let v = to[base + e];
            let nd = d + wt[base + e];
            if nd < dist[v] {
                dist[v] = nd;
                let pos = heap_len;
                if pos < heap_d.len() {
                    heap_d[pos] = nd;
                    heap_u[pos] = v;
                } else {
                    heap_d.push(nd);
                    heap_u.push(v);
                }
                heap_len += 1;
                let mut cur = pos;
                while cur > 0 {
                    let parent = (cur - 1) / 2;
                    if heap_d[cur] < heap_d[parent] {
                        heap_d.swap(cur, parent);
                        heap_u.swap(cur, parent);
                        cur = parent;
                    } else {
                        break;
                    }
                }
            }
        }
    }

    let mut total: i64 = 0;
    for i in 0..n {
        if dist[i] < inf {
            total += dist[i];
        }
    }
    total
}

fn main() {
    let res = dijkstra(100_000, 10);
    println!("{}", res);
}
