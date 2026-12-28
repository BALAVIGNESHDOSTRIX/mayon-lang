// H2-1: 5M-Element Sort (Quicksort + Mergesort on 5,000,000 integers)

fn quicksort(arr: &mut [i64], lo: isize, hi: isize) {
    if lo >= hi {
        return;
    }
    let mid = lo + (hi - lo) / 2;
    let pivot = arr[mid as usize];
    let mut i = lo;
    let mut j = hi;
    while i <= j {
        while arr[i as usize] < pivot {
            i += 1;
        }
        while arr[j as usize] > pivot {
            j -= 1;
        }
        if i <= j {
            arr.swap(i as usize, j as usize);
            i += 1;
            j -= 1;
        }
    }
    if lo < j {
        quicksort(arr, lo, j);
    }
    if i < hi {
        quicksort(arr, i, hi);
    }
}

fn mergesort(arr: &mut [i64], tmp: &mut [i64], lo: usize, hi: usize) {
    if lo >= hi {
        return;
    }
    let mid = lo + (hi - lo) / 2;
    mergesort(arr, tmp, lo, mid);
    mergesort(arr, tmp, mid + 1, hi);

    let mut i = lo;
    let mut j = mid + 1;
    let mut k = lo;
    while i <= mid && j <= hi {
        if arr[i] <= arr[j] {
            tmp[k] = arr[i];
            i += 1;
        } else {
            tmp[k] = arr[j];
            j += 1;
        }
        k += 1;
    }
    while i <= mid {
        tmp[k] = arr[i];
        i += 1;
        k += 1;
    }
    while j <= hi {
        tmp[k] = arr[j];
        j += 1;
        k += 1;
    }
    arr[lo..=hi].copy_from_slice(&tmp[lo..=hi]);
}

fn run_sort_bench(n: usize) -> i64 {
    let mut arr1 = Vec::with_capacity(n);
    let mut arr2 = Vec::with_capacity(n);
    let mut tmp = vec![0_i64; n];

    let mut seed: i64 = 1234567;
    for _ in 0..n {
        seed = (seed * 1103515245 + 12345) % 2147483647;
        arr1.push(seed);
        arr2.push(seed);
    }

    quicksort(&mut arr1, 0, (n as isize) - 1);
    mergesort(&mut arr2, &mut tmp, 0, n - 1);

    let mut checksum: i64 = 0;
    for i in 0..(n - 1) {
        if arr1[i] > arr1[i + 1] {
            return -1;
        }
        if arr1[i] != arr2[i] {
            return -2;
        }
        if i % 10000 == 0 {
            checksum += arr1[i] % 10000;
        }
    }
    if arr1[n - 1] != arr2[n - 1] {
        return -2;
    }
    checksum
}

fn main() {
    let res = run_sort_bench(5_000_000);
    println!("{}", res);
}
