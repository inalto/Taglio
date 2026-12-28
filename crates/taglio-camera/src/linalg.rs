//! Small dense solvers for problems whose size is only known at run time.

/// Solve the square system `a x = b` (row-major) with partial pivoting.
pub(crate) fn solve_dense(mut a: Vec<f64>, mut b: Vec<f64>) -> Option<Vec<f64>> {
    let n = b.len();
    if n == 0 || a.len() != n * n {
        return None;
    }
    let scale = a.iter().fold(0.0f64, |m, v| m.max(v.abs()));
    for i in 0..n {
        let p = (i..n).max_by(|&x, &y| a[x * n + i].abs().total_cmp(&a[y * n + i].abs()))?;
        let d = a[p * n + i];
        if !d.is_finite() || d.abs() <= scale * 1e-15 {
            return None;
        }
        if p != i {
            for c in 0..n {
                a.swap(i * n + c, p * n + c);
            }
            b.swap(i, p);
        }
        let (head, tail) = a.split_at_mut((i + 1) * n);
        let row = &head[i * n..];
        for r in i + 1..n {
            let t = &mut tail[(r - i - 1) * n..(r - i) * n];
            let f = t[i] / row[i];
            if f != 0.0 {
                for c in i..n {
                    t[c] -= f * row[c];
                }
                b[r] -= f * b[i];
            }
        }
    }
    for i in (0..n).rev() {
        let s: f64 = (i + 1..n).map(|c| a[i * n + c] * b[c]).sum();
        b[i] = (b[i] - s) / a[i * n + i];
    }
    b.iter().all(|v| v.is_finite()).then_some(b)
}

/// Normal equations `J^T J` (row-major), `J^T r` and the cost `r^T r`.
pub(crate) struct Normal {
    pub jtj: Vec<f64>,
    pub jtr: Vec<f64>,
    pub cost: f64,
}
/// Levenberg-Marquardt with Marquardt scaling. `linearise` returns `None` for invalid parameters.
/// Returns the final cost.
pub(crate) fn levenberg(
    p: &mut Vec<f64>,
    iterations: usize,
    linearise: impl Fn(&[f64]) -> Option<Normal>,
    cost: impl Fn(&[f64]) -> Option<f64>,
) -> Option<f64> {
    let n = p.len();
    let mut lambda = 1e-3;
    let mut cur = linearise(p)?;
    for _ in 0..iterations {
        let mut improved = false;
        for _ in 0..12 {
            let mut a = cur.jtj.clone();
            for i in 0..n {
                a[i * n + i] += lambda * a[i * n + i].max(1e-12);
            }
            if let Some(d) = solve_dense(a, cur.jtr.clone()) {
                let q: Vec<f64> = p.iter().zip(&d).map(|(p, d)| p - d).collect();
                if let Some(c) = cost(&q).filter(|c| *c < cur.cost) {
                    let gain = (cur.cost - c) / cur.cost.max(1e-300);
                    *p = q;
                    lambda = (lambda * 0.2).max(1e-12);
                    if gain < 1e-10 {
                        return Some(c);
                    }
                    improved = true;
                    break;
                }
            }
            lambda *= 5.0;
        }
        if !improved {
            break;
        }
        cur = linearise(p)?;
    }
    Some(cur.cost)
}
/// [`levenberg`] for a small residual function with a numeric Jacobian.
pub(crate) fn levenberg_numeric(p: &mut Vec<f64>, iterations: usize, f: impl Fn(&[f64]) -> Option<Vec<f64>>) -> Option<f64> {
    let n = p.len();
    let lin = |p: &[f64]| {
        let r = f(p)?;
        let mut cols = Vec::with_capacity(n);
        for i in 0..n {
            let h = (p[i].abs() * 1e-6).max(1e-9);
            let (mut a, mut b) = (p.to_vec(), p.to_vec());
            a[i] += h;
            b[i] -= h;
            let (a, b) = (f(&a)?, f(&b)?);
            cols.push(a.iter().zip(&b).map(|(a, b)| (a - b) / (2.0 * h)).collect::<Vec<_>>());
        }
        let dot = |a: &[f64], b: &[f64]| a.iter().zip(b).map(|(a, b)| a * b).sum::<f64>();
        let mut jtj = vec![0.0; n * n];
        for i in 0..n {
            for j in 0..n {
                jtj[i * n + j] = dot(&cols[i], &cols[j]);
            }
        }
        Some(Normal { jtj, jtr: cols.iter().map(|c| dot(c, &r)).collect(), cost: dot(&r, &r) })
    };
    levenberg(p, iterations, lin, |p| f(p).map(|r| r.iter().map(|v| v * v).sum()))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dense_and_lm() {
        let x = solve_dense(vec![0., 2., 1., 3.], vec![4., 7.]).unwrap();
        assert!((x[0] - 1.0).abs() < 1e-12 && (x[1] - 2.0).abs() < 1e-12);
        assert!(solve_dense(vec![1., 2., 2., 4.], vec![1., 2.]).is_none());
        // y = a exp(b t)
        let data: Vec<(f64, f64)> = (0..20).map(|i| (i as f64 * 0.1, 2.5 * (0.7 * i as f64 * 0.1).exp())).collect();
        let mut p = vec![1.0, 0.0];
        let c = levenberg_numeric(&mut p, 50, |p| Some(data.iter().map(|(t, y)| p[0] * (p[1] * t).exp() - y).collect())).unwrap();
        assert!(c < 1e-12 && (p[0] - 2.5).abs() < 1e-6 && (p[1] - 0.7).abs() < 1e-6);
    }
}
