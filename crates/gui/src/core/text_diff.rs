//! Line difference shown to the person before an agent's edit is applied.

/// Files with more differing lines than this are shown as replaced as a whole.
const MAX_CELLS: usize = 4_000_000;
const CONTEXT: usize = 3;

#[derive(Clone, Copy, PartialEq)]
enum Step {
    Same,
    Removed,
    Added,
}

/// Unified difference with three lines of context, or an empty text when equal.
pub fn unified(old: &str, new: &str) -> String {
    let (a, b): (Vec<&str>, Vec<&str>) = (old.lines().collect(), new.lines().collect());
    let steps = steps(&a, &b);
    let mut out = String::new();
    if steps.iter().all(|s| *s == Step::Same) {
        if old != new {
            out.push_str("(only line endings or the final newline differ)\n");
        }
        return out;
    }
    let near: Vec<bool> = {
        let mut near = vec![false; steps.len()];
        for (i, step) in steps.iter().enumerate() {
            if *step != Step::Same {
                let last = (i + CONTEXT).min(steps.len() - 1);
                near[i.saturating_sub(CONTEXT)..=last].fill(true);
            }
        }
        near
    };
    let (mut i, mut j, mut at) = (0, 0, 0);
    while at < steps.len() {
        if !near[at] {
            i += 1;
            j += 1;
            at += 1;
            continue;
        }
        let end = near[at..].iter().position(|n| !n).map_or(steps.len(), |n| at + n);
        let hunk = &steps[at..end];
        let removed = hunk.iter().filter(|s| **s != Step::Added).count();
        let added = hunk.iter().filter(|s| **s != Step::Removed).count();
        out.push_str(&format!("@@ -{},{removed} +{},{added} @@\n", i + 1, j + 1));
        for step in hunk {
            let (sign, line) = match step {
                Step::Same => (' ', a[i]),
                Step::Removed => ('-', a[i]),
                Step::Added => ('+', b[j]),
            };
            out.push(sign);
            out.push_str(line);
            out.push('\n');
            i += usize::from(*step != Step::Added);
            j += usize::from(*step != Step::Removed);
        }
        at = end;
    }
    out
}

/// How many lines were added and removed.
pub fn counts(diff: &str) -> (usize, usize) {
    let count = |sign| diff.lines().filter(|l| l.starts_with(sign)).count();
    (count('+'), count('-'))
}

fn steps(a: &[&str], b: &[&str]) -> Vec<Step> {
    let head = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    let tail = a[head..].iter().rev().zip(b[head..].iter().rev()).take_while(|(x, y)| x == y).count();
    let (ma, mb) = (&a[head..a.len() - tail], &b[head..b.len() - tail]);
    let mut out = vec![Step::Same; head];
    let (n, m) = (ma.len(), mb.len());
    if n == 0 || m == 0 || n.saturating_mul(m) > MAX_CELLS {
        out.extend(std::iter::repeat_n(Step::Removed, n));
        out.extend(std::iter::repeat_n(Step::Added, m));
    } else {
        // Longest common subsequence, counted from the end.
        let width = m + 1;
        let mut common = vec![0u32; (n + 1) * width];
        for i in (0..n).rev() {
            for j in (0..m).rev() {
                common[i * width + j] = if ma[i] == mb[j] {
                    common[(i + 1) * width + j + 1] + 1
                } else {
                    common[(i + 1) * width + j].max(common[i * width + j + 1])
                };
            }
        }
        let (mut i, mut j) = (0, 0);
        while i < n || j < m {
            if i < n && j < m && ma[i] == mb[j] {
                out.push(Step::Same);
                i += 1;
                j += 1;
            } else if j == m || i < n && common[(i + 1) * width + j] >= common[i * width + j + 1] {
                out.push(Step::Removed);
                i += 1;
            } else {
                out.push(Step::Added);
                j += 1;
            }
        }
    }
    out.extend(std::iter::repeat_n(Step::Same, tail));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shows_only_the_changed_lines_with_context() {
        let old = "a\nb\nc\nd\ne\nf\ng\nh\ni\n";
        let new = "a\nb\nc\nd\nE\nf\ng\nh\ni\n";
        assert_eq!(unified(old, new), "@@ -2,7 +2,7 @@\n b\n c\n d\n-e\n+E\n f\n g\n h\n");
        assert_eq!(unified(old, old), "");
        assert_eq!(counts(&unified(old, new)), (1, 1));
    }

    #[test]
    fn distant_changes_are_separate_blocks() {
        let old: String = (1..=30).map(|n| format!("{n}\n")).collect();
        let new = old.replace("\n3\n", "\n3\nnew\n").replace("\n28\n", "\n");
        let diff = unified(&old, &new);
        assert_eq!(diff.matches("@@ -").count(), 2, "{diff}");
        assert!(diff.contains("+new\n") && diff.contains("-28\n"), "{diff}");
        assert!(diff.contains("@@ -25,6 +26,5 @@"), "{diff}");
    }

    #[test]
    fn new_empty_and_line_ending_only_changes_are_readable() {
        assert_eq!(unified("", "x\ny\n"), "@@ -1,0 +1,2 @@\n+x\n+y\n");
        assert_eq!(unified("x\n", ""), "@@ -1,1 +1,0 @@\n-x\n");
        assert!(unified("x\r\n", "x\n").contains("line endings"));
        let big = |c: &str| format!("{c}\n").repeat(3000);
        assert_eq!(counts(&unified(&big("a"), &big("b"))), (3000, 3000));
    }
}
