import os
from pathlib import Path
import time


def compute_net_amount(gross: int, region: int) -> int:
    # Regional tax/fee & volume tier discount in basis points
    discounted = gross
    if gross >= 5000:
        discounted = (gross * 90) // 100
    elif gross >= 2000:
        discounted = (gross * 95) // 100

    if region == 0:
        return discounted + 15
    elif region == 1:
        return discounted + 25
    elif region == 2:
        return discounted + 10
    return discounted + 30


def run_etl_pipeline(num_rows: int) -> int:
    # 1. Extract: build 500,000 columnar e-commerce transaction records
    amounts = [0]
    regions = [0]
    risk_scores = [0]
    statuses = [0]

    # Seed first row, then append remaining rows
    amounts[0] = 1200
    regions[0] = 0
    risk_scores[0] = 10
    statuses[0] = 1

    for i in range(1, num_rows):
        amt = 100 + ((i * 73 + 19) % 7500)
        reg = (i * 3 + 1) % 4
        risk = (i * 17 + 5) % 100
        status = 1
        if i % 13 == 0:
            status = 0
        amounts.append(amt)
        regions.append(reg)
        risk_scores.append(risk)
        statuses.append(status)

    # 2. Transform, Clean & 5-Row Sliding-Window Fraud Detection + Group-By Region
    region_totals = [0, 0, 0, 0]
    valid_orders = 0
    fraud_alerts = 0
    total_net_revenue = 0

    n = len(amounts)
    for i in range(n):
        if statuses[i] == 0:
            continue

        net = compute_net_amount(amounts[i], regions[i])
        r = regions[i]
        region_totals[r] = region_totals[r] + net
        total_net_revenue += net
        valid_orders += 1

        if i >= 4:
            win_sum = (
                amounts[i - 4]
                + amounts[i - 3]
                + amounts[i - 2]
                + amounts[i - 1]
                + amounts[i]
            )
            win_avg = win_sum // 5
            if amounts[i] > (win_avg * 2) and risk_scores[i] >= 75:
                fraud_alerts += 1

    print(valid_orders)
    print(fraud_alerts)
    print(region_totals[0])
    print(region_totals[1])
    print(region_totals[2])
    print(region_totals[3])
    return total_net_revenue


if __name__ == "__main__":
    t0 = int(time.time() * 1000)
    total_revenue = run_etl_pipeline(500000)

    status_file = Path("target/etl_pipeline_status.txt")
    status_file.write_text("ETL_OK:500000_ROWS")
    if os.path.exists("target/etl_pipeline_status.txt"):
        persisted = status_file.read_text()
        print(persisted)
    env_os = os.getenv("OS")
    print(env_os)
    status_file.unlink()

    elapsed = int(time.time() * 1000) - t0
    print(total_revenue)
    print(elapsed)
