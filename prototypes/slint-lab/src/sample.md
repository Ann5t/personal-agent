### 焦距与折射率

材料和口径不变，**表面越平，焦距越长**。从 $f_1=74\,\mathrm{mm}$ 到 $f_2=100\,\mathrm{mm}$，用 `focal_length(r)` 验算。

假定空气中的双凸薄透镜对称，两侧的曲率半径分别是 $R$ 与 $-R$。由 $f=\frac{R}{2(n-1)}$ 可见，折射率不变时，焦距与曲率半径成正比。

$$
\frac{1}{f}=(n-1)\left(\frac{1}{R_1}-\frac{1}{R_2}\right)=\frac{2(n-1)}{R}
$$

### 用 Python 验算

```python
def focal_length(radius, n=1.5):
    return radius / (2 * (n - 1))

for r in (74, 100):
    print(f"{focal_length(r):.1f} mm")
```

改变焦距后，比较相同入射高度下的出射角。这里只改变曲率，不能把结论推广到所有减薄方式。
