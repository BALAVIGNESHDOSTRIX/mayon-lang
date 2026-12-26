# Sieve of Eratosthenes up to 1,000,000

def sieve_count(limit: int) -> int:
    is_prime = [1] * limit
    is_prime[0] = 0
    is_prime[1] = 0

    p = 2
    while p * p < limit:
        if is_prime[p] == 1:
            multiple = p * p
            while multiple < limit:
                is_prime[multiple] = 0
                multiple += p
        p += 1

    count = 0
    for i in range(2, limit):
        count += is_prime[i]
    return count

if __name__ == "__main__":
    res = sieve_count(1000000)
    print(res)
