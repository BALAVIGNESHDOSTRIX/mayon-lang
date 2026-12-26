# Realistic Python order-pricing and batch-aggregation script
# Transpiles directly to Mayon via `mayon migrate` with 0 manual edits

def apply_discount_bps(subtotal: int, tier: int) -> int:
    if tier >= 3:
        return subtotal * 85
    if tier == 2:
        return subtotal * 90
    if tier == 1:
        return subtotal * 95
    return subtotal * 100


def compute_order_total(unit_price: int, qty: int, tier: int, fee: int) -> int:
    subtotal = unit_price * qty
    discounted = apply_discount_bps(subtotal, tier)
    return discounted + fee


def aggregate_orders_batch(seed: int, depth: int) -> int:
    if depth <= 0:
        tier = seed % 4
        price = 100 + (seed % 50)
        qty = 1 + (seed % 5)
        return compute_order_total(price, qty, tier, 250)
    left = aggregate_orders_batch(seed * 2, depth - 1)
    right = aggregate_orders_batch(seed * 2 + 1, depth - 1)
    return left + right


if __name__ == "__main__":
    # Aggregates 2^18 = 262,144 orders
    res = aggregate_orders_batch(1, 18)
    print(res)
