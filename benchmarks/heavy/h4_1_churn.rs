// H4-1: 10M Scoped Heap Allocation Churn (Zero-Leak Flat-RSS Stress)

struct Record {
    _id: i64,
    val: i64,
}

fn run_churn(iters: i64) -> i64 {
    let digits = ["0", "1", "2", "3", "4", "5", "6", "7", "8", "9"];
    let mut acc: i64 = 0;
    for i in 0..iters {
        let d = digits[(i % 10) as usize];
        let mut s1 = String::with_capacity(4);
        s1.push_str("k_");
        s1.push_str(d);
        let mut s2 = String::with_capacity(6);
        s2.push_str(&s1);
        s2.push_str("_v");
        let mut tmp_list = Vec::with_capacity(2);
        tmp_list.push(i % 97);
        tmp_list.push((i * 3) % 89);
        let rec = Record {
            _id: i,
            val: (i * 7 + 13) % 1000,
        };
        acc += rec.val + tmp_list[0] + tmp_list[1] + (s2.len() as i64);
    }
    acc
}

fn main() {
    let res = run_churn(2_000_000);
    println!("{}", res);
}
