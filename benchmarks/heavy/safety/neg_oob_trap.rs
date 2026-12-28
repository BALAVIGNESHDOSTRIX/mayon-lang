fn main() {
    let arr = vec![1_i64, 2, 3, 4, 5, 6, 7, 8, 9, 10];
    let idx = std::hint::black_box(100_usize);
    let v = arr[idx];
    println!("{}", v);
}
