from pricing import calculate_trip_fare


def dispatch_fleet_batch(seed: int, depth: int) -> int:
    if depth <= 0:
        zone = 1 + (seed % 3)
        km = 2 + (seed % 18)
        demand = 1 + (seed % 3)
        tip = (seed % 4) * 50
        return calculate_trip_fare(zone, km, demand, tip)
    left = dispatch_fleet_batch(seed * 2, depth - 1)
    right = dispatch_fleet_batch(seed * 2 + 1, depth - 1)
    return left + right
