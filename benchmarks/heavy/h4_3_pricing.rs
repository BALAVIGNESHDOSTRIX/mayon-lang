// H4-3: Opaque rlib library

#[inline(never)]
pub fn compute_fee(amount: i64, tier: i64) -> i64 {
    assert!(amount > 0);
    (amount * (tier + 3)) / 100 + tier
}
