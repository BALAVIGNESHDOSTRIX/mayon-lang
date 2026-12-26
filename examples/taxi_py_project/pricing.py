def base_fare(zone: int) -> int:
    if zone >= 3:
        return 500
    if zone == 2:
        return 350
    return 250


def distance_charge(km: int, rate_per_km: int) -> int:
    return km * rate_per_km


def apply_surge_bps(amount: int, demand_level: int) -> int:
    if demand_level >= 3:
        return amount * 150
    if demand_level == 2:
        return amount * 125
    return amount * 100


def calculate_trip_fare(zone: int, km: int, demand_level: int, tip: int) -> int:
    base = base_fare(zone)
    dist = distance_charge(km, 120)
    surged = apply_surge_bps(base + dist, demand_level)
    return surged + tip
