// H3-3: Multi-Threaded MPMC Channel Pipeline (4 producers + 4 consumers, 1,000,000 msgs)

use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex};
use std::thread;

const MSGS_PER_THREAD: i64 = 250_000;

struct MpmcChan {
    inner: Mutex<VecDeque<i64>>,
    cv: Condvar,
}

impl MpmcChan {
    fn new() -> Self {
        Self {
            inner: Mutex::new(VecDeque::new()),
            cv: Condvar::new(),
        }
    }
    fn send(&self, val: i64) {
        let mut q = self.inner.lock().unwrap();
        q.push_back(val);
        self.cv.notify_one();
    }
    fn recv(&self) -> i64 {
        let mut q = self.inner.lock().unwrap();
        loop {
            if let Some(v) = q.pop_front() {
                return v;
            }
            q = self.cv.wait(q).unwrap();
        }
    }
}

fn main() {
    let ch = Arc::new(MpmcChan::new());
    let mut producers = Vec::new();
    let mut consumers = Vec::new();

    for _ in 0..4 {
        let c = Arc::clone(&ch);
        producers.push(thread::spawn(move || {
            for i in 1..=MSGS_PER_THREAD {
                c.send(i);
            }
        }));
    }

    for _ in 0..4 {
        let c = Arc::clone(&ch);
        consumers.push(thread::spawn(move || -> i64 {
            let mut acc: i64 = 0;
            for _ in 0..MSGS_PER_THREAD {
                let v = c.recv();
                acc += (v * 3 + 7) % 1000003;
            }
            acc
        }));
    }

    for p in producers {
        p.join().unwrap();
    }
    let mut total: i64 = 0;
    for c in consumers {
        total += c.join().unwrap();
    }
    println!("{}", total);
}
