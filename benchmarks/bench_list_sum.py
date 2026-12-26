def sum_list(n: int) -> int:
    nums = []
    for i in range(0, n):
        nums.append(i % 97)
    total = 0
    for i in range(0, len(nums)):
        total += nums[i]
    return total


if __name__ == "__main__":
    res = sum_list(500000)
    print(res)
