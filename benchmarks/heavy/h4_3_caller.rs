// H4-3: Consumer calling rlib 10,000,000 times

extern crate h4_3_pricing;

fn main() {
    let mut total: i64 = 0;
    for i in 0..10_000_000_i64 {
        total += h4_3_pricing::compute_fee(i + 1, i % 5);
    }
    println!("{}", total);
}
