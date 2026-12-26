from dispatch import dispatch_fleet_batch


if __name__ == "__main__":
    # Dispatches 2^16 = 65,536 trips
    total_revenue = dispatch_fleet_batch(1, 16)
    print(total_revenue)
