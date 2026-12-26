def count_primes_chunk(chunk_id: int) -> int:
    chunk = 50000
    start = chunk_id * chunk + 2
    end = start + chunk
    count = 0
    for n in range(start, end):
        is_prime = True
        d = 2
        while d * d <= n:
            if n % d == 0:
                is_prime = False
                break
            d += 1
        if is_prime:
            count += 1
    return count

if __name__ == "__main__":
    total = sum(count_primes_chunk(i) for i in range(4))
    print(total)
