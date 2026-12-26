def is_prime(n: int) -> int:
    if n < 2:
        return 0
    d = 2
    while d * d <= n:
        if n % d == 0:
            return 0
        d += 1
    return 1


def count_primes(limit: int) -> int:
    count = 0
    for n in range(2, limit):
        count += is_prime(n)
    return count


if __name__ == "__main__":
    res = count_primes(100000)
    print(res)
