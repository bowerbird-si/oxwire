//! PHP 8.4.27 regular sort's comparison schedule.
//!
//! Reference: <https://github.com/php/php-src/blob/php-8.4.27/Zend/zend_sort.c>
//! The exact operand order and probe sequence matter. PHP can compare two
//! different integer strings as equal to a third, rounded decimal string.

use std::cmp::Ordering;

pub(super) fn sort_regular<T>(values: Vec<T>, compare: impl Fn(&T, &T) -> Ordering) -> Vec<T> {
    // PHP's sort and ksort break a tie by the bucket's original position,
    // before zend_sort makes any further comparisons.
    let mut ranked: Vec<_> = values.into_iter().enumerate().collect();
    sort(&mut ranked, &|(i, a), (j, b)| {
        compare(a, b).then_with(|| i.cmp(j)).is_gt()
    });
    ranked.into_iter().map(|(_, value)| value).collect()
}

fn sort<T>(mut values: &mut [T], greater: &impl Fn(&T, &T) -> bool) {
    while values.len() > 16 {
        let middle = values.len() / 2;
        let last = values.len() - 1;
        if values.len() >= 1024 {
            let quarter = middle / 2;
            order_sample(values, &[0, quarter, middle, middle + quarter, last], greater);
        } else {
            order_sample(values, &[0, middle, last], greater);
        }
        // Keep the pivot in slot one while the two scans consume the interior.
        values.swap(1, middle);
        let pivot = partition(values, greater);

        // Sort the smaller partition recursively, then loop over the larger.
        // Zend chooses the right side for recursion if they have equal lengths.
        let (left, rest) = values.split_at_mut(pivot);
        let right = &mut rest[1..];
        if left.len() < right.len() {
            sort(left, greater);
            values = right;
        } else {
            sort(right, greater);
            values = left;
        }
    }
    insertion_pass(values, greater);
}

fn partition<T>(values: &mut [T], greater: &impl Fn(&T, &T) -> bool) -> usize {
    let (mut front, mut back) = (2, values.len() - 1);
    'scan: loop {
        while greater(&values[1], &values[front]) {
            front += 1;
            if front == back {
                break 'scan;
            }
        }
        back -= 1;
        if front == back {
            break;
        }
        while greater(&values[back], &values[1]) {
            back -= 1;
            if front == back {
                break 'scan;
            }
        }
        values.swap(front, back);
        front += 1;
        if front == back {
            break;
        }
    }
    values.swap(1, front - 1);
    front - 1
}

fn insertion_pass<T>(values: &mut [T], greater: &impl Fn(&T, &T) -> bool) {
    if values.len() <= 5 {
        let sample = [0, 1, 2, 3, 4];
        order_sample(values, &sample[..values.len()], greater);
        return;
    }
    for next in 1..6 {
        let mut slot = next;
        while slot > 0 && greater(&values[slot - 1], &values[next]) {
            slot -= 1;
        }
        values[slot..=next].rotate_right(1);
    }
    for next in 6..values.len() {
        let mut probe = next - 1;
        if !greater(&values[probe], &values[next]) {
            continue;
        }
        // Probe every other slot, then narrow the insertion point. Do not
        // change the direction of the comparison at slot zero.
        let slot = loop {
            probe -= 2;
            if !greater(&values[probe], &values[next]) {
                let between = probe + 1;
                break if greater(&values[between], &values[next]) {
                    between
                } else {
                    between + 1
                };
            }
            if probe == 0 {
                break 0;
            }
            if probe == 1 {
                break usize::from(greater(&values[next], &values[0]));
            }
        };
        values[slot..=next].rotate_right(1);
    }
}

fn order_sample<T>(values: &mut [T], sample: &[usize], greater: &impl Fn(&T, &T) -> bool) {
    match sample {
        [] | [_] => {}
        [a, b] => {
            let (a, b) = (*a, *b);
            if greater(&values[a], &values[b]) {
                values.swap(a, b);
            }
        }
        [a, b, c, ..] => {
            let (a, b, c) = (*a, *b, *c);
            if !greater(&values[a], &values[b]) {
                if greater(&values[b], &values[c]) {
                    values.swap(b, c);
                    if greater(&values[a], &values[b]) {
                        values.swap(a, b);
                    }
                }
            } else if !greater(&values[c], &values[b]) {
                values.swap(a, c);
            } else {
                values.swap(a, b);
                if greater(&values[b], &values[c]) {
                    values.swap(b, c);
                }
            }
            // The four- and five-element cases extend the ordered triple
            // with adjacent comparisons in reverse order.
            for (end, _) in sample.iter().enumerate().skip(3) {
                for pair in sample[..=end].windows(2).rev() {
                    let (left, right) = (pair[0], pair[1]);
                    if !greater(&values[left], &values[right]) {
                        break;
                    }
                    values.swap(left, right);
                }
            }
        }
    }
}
