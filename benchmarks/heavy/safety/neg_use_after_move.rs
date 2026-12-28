fn consume(v: Vec<i64>) -> usize {
    v.len()
}

fn main() {
    let data = vec![1_i64, 2, 3];
    let a = consume(data);
    println!("{}", a + data.len());
}
