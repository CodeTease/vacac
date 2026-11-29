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
        let distance = distance(&name_chars, &candidate.chars().collect::<Vec<_>>());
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

/// Restricted Damerau-Levenshtein distance, including adjacent transpositions.
fn distance(left: &[char], right: &[char]) -> usize {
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

#[cfg(test)]
mod tests {
    use super::closest_match;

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
}
