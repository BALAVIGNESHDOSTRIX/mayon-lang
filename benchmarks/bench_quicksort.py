# Deterministic In-Place Quicksort (100,000 elements)
import sys
sys.setrecursionlimit(20000)

def quicksort(arr: list, lo: int, hi: int) -> None:
    if lo >= hi:
        return
    mid = (lo + hi) // 2
    pivot = arr[mid]
    i = lo
    j = hi
    while i <= j:
        while arr[i] < pivot:
            i += 1
        while arr[j] > pivot:
            j -= 1
        if i <= j:
            tmp = arr[i]
            arr[i] = arr[j]
            arr[j] = tmp
            i += 1
            j -= 1
    if lo < j:
        quicksort(arr, lo, j)
    if i < hi:
        quicksort(arr, i, hi)

def run_sort_bench(n: int) -> int:
    arr = []
    seed = 1234567
    for _ in range(n):
        seed = (seed * 1103515245 + 12345) % 2147483647
        arr.append(seed)

    quicksort(arr, 0, n - 1)

    checksum = 0
    for i in range(n - 1):
        if arr[i] > arr[i + 1]:
            return -1
        if i % 1000 == 0:
            checksum += arr[i] % 10000
    return checksum

if __name__ == "__main__":
    res = run_sort_bench(100000)
    print(res)
