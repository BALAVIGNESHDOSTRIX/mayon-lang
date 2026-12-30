import time


def foreach_checksum(nums: list[int], passes: int) -> int:
    acc = 0
    for _p in range(passes):
        for x in nums:
            acc = (acc + x * 3 + 1) % 1000000007
    return acc


def nested_foreach_sum(a: list[int], b: list[int]) -> int:
    total = 0
    for x in a:
        for y in b:
            total += x * y
    return total


if __name__ == "__main__":
    t0 = int(time.time() * 1000)
    nums = [0]
    nums[0] = 17
    for i in range(1, 500000):
        nums.append((i * 13 + 7) % 1000)

    c = foreach_checksum(nums, 20)
    n = nested_foreach_sum([1, 2, 3], [10, 20, 30])
    elapsed = int(time.time() * 1000) - t0

    print(c)
    print(n)
    print(elapsed)
