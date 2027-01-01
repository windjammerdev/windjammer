# Python twin of bench/interp_vs_rust/matmul.wj: 120x120 integer matrix multiply on flat lists.
n = 120
a = []
b = []
for i in range(n * n):
    a.append(i % 13 + 1)
    b.append(i % 7 + 2)
c = []
for r in range(n):
    for col in range(n):
        s = 0
        for k in range(n):
            s += a[r * n + k] * b[k * n + col]
        c.append(s)
tr = 0
for d in range(n):
    tr += c[d * n + d]
print(f"{tr} {c[n * n - 1]}")
