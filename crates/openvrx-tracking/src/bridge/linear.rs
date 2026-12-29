//! Small systems of linear equations.

/// `N` rows of `M` numbers.
pub(super) type Matrix<const N: usize, const M: usize> = [[f64; M]; N];

/// Solve `a * x = b` for each column of `b`, or `None` when `a` says too
/// little.
pub(super) fn solve<const N: usize, const M: usize>(mut a: Matrix<N, N>, mut b: Matrix<N, M>) -> Option<Matrix<N, M>> {
    for column in 0..N {
        let pivot = (column..N).max_by(|x, y| a[*x][column].abs().total_cmp(&a[*y][column].abs()))?;
        let size = a[pivot][column];
        if !size.is_finite() || size.abs() < 1e-12 {
            return None;
        }
        a.swap(pivot, column);
        b.swap(pivot, column);
        a[column].iter_mut().for_each(|value| *value /= size);
        b[column].iter_mut().for_each(|value| *value /= size);
        let (row_a, row_b) = (a[column], b[column]);
        for row in (0..N).filter(|row| *row != column) {
            let share = a[row][column];
            a[row].iter_mut().zip(row_a).for_each(|(value, above)| *value -= share * above);
            b[row].iter_mut().zip(row_b).for_each(|(value, above)| *value -= share * above);
        }
    }
    Some(b)
}

/// The inverse.
pub(super) fn inverse<const N: usize>(a: Matrix<N, N>) -> Option<Matrix<N, N>> {
    let mut one = [[0.0; N]; N];
    (0..N).for_each(|i| one[i][i] = 1.0);
    solve(a, one)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_solves_what_has_an_answer() {
        // The first pivot is 0, so rows have to change places.
        let a = [[0.0, 2.0, 1.0], [1.0, -1.0, 0.5], [3.0, 0.0, 4.0]];
        let x = [1.0, -2.0, 0.25];
        let b = a.map(|row| [row.iter().zip(x).map(|(a, x)| a * x).sum::<f64>()]);
        for (found, real) in solve(a, b).unwrap().iter().zip(x) {
            assert!((found[0] - real).abs() < 1e-12);
        }
        let product = |a: Matrix<3, 3>, b: Matrix<3, 3>, i: usize, j: usize| (0..3).map(|k| a[i][k] * b[k][j]).sum::<f64>();
        let inverse = inverse(a).unwrap();
        for (i, j) in (0..9).map(|n| (n / 3, n % 3)) {
            assert!((product(a, inverse, i, j) - f64::from(u8::from(i == j))).abs() < 1e-12);
        }
        assert_eq!(solve([[1.0, 2.0], [2.0, 4.0]], [[1.0], [2.0]]), None);
    }
}
