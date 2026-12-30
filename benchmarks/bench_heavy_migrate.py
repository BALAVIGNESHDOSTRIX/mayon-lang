import os
from pathlib import Path
import time


def count_prime_checksum(limit: int) -> int:
    checksum = 0
    for n in range(2, limit):
        is_prime = 1
        d = 2
        while d * d <= n:
            if n % d == 0:
                is_prime = 0
                break
            d += 1
        if is_prime == 1:
            checksum += n
    return checksum


def heavy_mix_checksum(rounds: int) -> int:
    acc = 0
    for i in range(rounds):
        acc = (acc * 31 + i % 97) % 1000000007
    return acc


if __name__ == "__main__":
    t0 = int(time.time() * 1000)
    prime_sum = count_prime_checksum(250000)
    mix_sum = heavy_mix_checksum(5000000)
    total = prime_sum + mix_sum

    tmp_path = Path("target/bench_heavy_migrate_tmp.txt")
    tmp_path.write_text("heavy-bench-ok")
    if os.path.exists("target/bench_heavy_migrate_tmp.txt"):
        status = tmp_path.read_text()
        print(status)
    env_os = os.getenv("OS")
    print(env_os)
    tmp_path.unlink()

    elapsed = int(time.time() * 1000) - t0
    print(total)
    print(elapsed)
