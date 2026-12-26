# Dense Matrix Multiplication (160x160 = 4,096,000 FMA ops)

def matmul_checksum(n: int) -> float:
    a = []
    b = []
    c = []

    for i in range(n * n):
        va = 0.25
        vb = 0.5
        if i % 3 == 0:
            a.append(va + 1.0)
        else:
            a.append(va)
        if i % 5 == 0:
            b.append(vb + 0.5)
        else:
            b.append(vb)
        c.append(0.0)

    for i in range(n):
        row_offset = i * n
        for k in range(n):
            aik = a[row_offset + k]
            b_offset = k * n
            for j in range(n):
                c[row_offset + j] = c[row_offset + j] + aik * b[b_offset + j]

    total = 0.0
    for idx in range(n * n):
        total = total + c[idx]
    return total + 0.25

if __name__ == "__main__":
    res = matmul_checksum(160)
    print(res)
