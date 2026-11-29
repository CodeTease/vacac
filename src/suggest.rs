/// Pick the unique closest spelling among `candidates`, if any is close enough.
///
/// The threshold grows with the input length and a tie between two equally
/// close candidates produces no suggestion, so a typo fix is only offered when
/// there is one obvious answer.
pub(crate) fn closest_match<'a>(
    name: &str,
    candidates: impl IntoIterator<Item = &'a str>,
) -> Option<&'a str> {
    let name_chars = name.chars().collect::<Vec<_>>();
    let threshold = match name_chars.len() {
        0..=3 => 1,
        4..=7 => 2,
        _ => 3,
    };
    let mut best: Option<(usize, &str)> = None;
    let mut tied = false;
    for candidate in candidates {
        if candidate == name {
            continue;
        }
        let candidate_chars = candidate.chars().collect::<Vec<_>>();
        let distance = distance(&name_chars, &candidate_chars, threshold);
        if distance > threshold {
            continue;
        }
        match best {
            Some((best_distance, _)) if distance > best_distance => {}
            Some((best_distance, _)) if distance == best_distance => tied = true,
            _ => {
                best = Some((distance, candidate));
                tied = false;
            }
        }
    }
    best.filter(|_| !tied).map(|(_, candidate)| candidate)
}

/// Restricted Damerau-Levenshtein distance, including adjacent transpositions,
/// computed inside a diagonal band of `threshold` cells.
///
/// An alignment with at most `threshold` edits never leaves the band, so this
/// preserves the full-table result while keeping memory and work proportional
/// to the band. Comparisons that cannot fit are rejected with `threshold + 1`
/// without allocating the full table.
fn distance(left: &[char], right: &[char], threshold: usize) -> usize {
    let exceeded = threshold + 1;
    if left.len().abs_diff(right.len()) > threshold {
        return exceeded;
    }
    let (_, first_hi) = band(0, right.len(), threshold);
    // Only three rows are live: the transposition case reaches back two rows.
    let mut two_rows_back = Vec::new();
    let (mut two_lo, mut two_hi) = (0, 0);
    let mut previous = (0..=first_hi)
        .map(|column| column.min(exceeded))
        .collect::<Vec<_>>();
    let (mut previous_lo, mut previous_hi) = (0, first_hi);
    for left_index in 1..=left.len() {
        let (lo, hi) = band(left_index, right.len(), threshold);
        let mut current = vec![exceeded; hi - lo + 1];
        for right_index in lo..=hi {
            let mut value = if right_index == 0 {
                left_index
            } else {
                exceeded
            };
            if right_index > 0 {
                value = value.min(row_cell(&current, lo, hi, right_index - 1, exceeded) + 1);
                let substitution = row_cell(
                    &previous,
                    previous_lo,
                    previous_hi,
                    right_index - 1,
                    exceeded,
                ) + usize::from(left[left_index - 1] != right[right_index - 1]);
                value = value.min(substitution);
            }
            value =
                value.min(row_cell(&previous, previous_lo, previous_hi, right_index, exceeded) + 1);
            if left_index > 1
                && right_index > 1
                && left[left_index - 1] == right[right_index - 2]
                && left[left_index - 2] == right[right_index - 1]
            {
                let transposition =
                    row_cell(&two_rows_back, two_lo, two_hi, right_index - 2, exceeded) + 1;
                value = value.min(transposition);
            }
            current[right_index - lo] = value.min(exceeded);
        }
        two_rows_back = std::mem::take(&mut previous);
        (two_lo, two_hi) = (previous_lo, previous_hi);
        previous = current;
        (previous_lo, previous_hi) = (lo, hi);
    }
    row_cell(&previous, previous_lo, previous_hi, right.len(), exceeded)
}

/// Inclusive column range within `threshold` of the diagonal at `index`.
fn band(index: usize, length: usize, threshold: usize) -> (usize, usize) {
    (
        index.saturating_sub(threshold),
        length.min(index + threshold),
    )
}

/// Read a banded cell, treating columns outside the band as too expensive.
fn row_cell(row: &[usize], lo: usize, hi: usize, column: usize, exceeded: usize) -> usize {
    if row.is_empty() || column < lo || column > hi {
        exceeded
    } else {
        row[column - lo]
    }
}

#[cfg(test)]
mod tests {
    use super::{closest_match, distance};

    #[test]
    fn suggests_a_unique_close_field_name() {
        assert_eq!(closest_match("lef", ["left", "right"]), Some("left"));
        assert_eq!(closest_match("rigth", ["left", "right"]), Some("right"));
        assert_eq!(closest_match("valu", ["count", "value"]), Some("value"));
    }

    #[test]
    fn skips_exact_matches_and_distant_names() {
        assert_eq!(closest_match("left", ["left", "right"]), None);
        assert_eq!(closest_match("missing", ["left", "right"]), None);
    }

    #[test]
    fn ambiguity_and_length_thresholds_suppress_suggestions() {
        assert_eq!(closest_match("ab", ["ac", "ad"]), None);
        assert_eq!(closest_match("cnt", ["count"]), None);
    }

    #[test]
    fn banded_distance_matches_the_full_table_within_the_bound() {
        let cases = [
            ("", ""),
            ("a", ""),
            ("abc", "abc"),
            ("abcd", "abdc"),
            ("kitten", "sitting"),
            ("ca", "abc"),
            ("a cat", "an act"),
        ];
        for (left, right) in cases {
            let left_chars = left.chars().collect::<Vec<_>>();
            let right_chars = right.chars().collect::<Vec<_>>();
            for threshold in 1..=3 {
                let expected = full_distance(&left_chars, &right_chars);
                let actual = distance(&left_chars, &right_chars, threshold);
                assert_eq!(actual, expected.min(threshold + 1), "{left:?} vs {right:?}");
            }
        }
    }

    #[test]
    fn long_equal_length_names_are_rejected_quickly() {
        let name = "a".repeat(10_000);
        let candidate = "b".repeat(10_000);
        assert_eq!(closest_match(&name, [candidate.as_str()]), None);
    }

    /// Unbounded reference implementation used to validate the banded version.
    fn full_distance(left: &[char], right: &[char]) -> usize {
        let mut table = vec![vec![0usize; right.len() + 1]; left.len() + 1];
        for (index, row) in table.iter_mut().enumerate() {
            row[0] = index;
        }
        for (index, cell) in table[0].iter_mut().enumerate() {
            *cell = index;
        }
        for left_index in 1..=left.len() {
            for right_index in 1..=right.len() {
                let substitution = usize::from(left[left_index - 1] != right[right_index - 1]);
                let mut value = (table[left_index - 1][right_index] + 1)
                    .min(table[left_index][right_index - 1] + 1)
                    .min(table[left_index - 1][right_index - 1] + substitution);
                if left_index > 1
                    && right_index > 1
                    && left[left_index - 1] == right[right_index - 2]
                    && left[left_index - 2] == right[right_index - 1]
                {
                    value = value.min(table[left_index - 2][right_index - 2] + 1);
                }
                table[left_index][right_index] = value;
            }
        }
        table[left.len()][right.len()]
    }
}
