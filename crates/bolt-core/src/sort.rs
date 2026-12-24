//! Sorting produces a permutation; the listing itself is never reordered.

use crate::listing::Listing;
use std::cmp::Ordering;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SortKey {
    Name,
    Size,
    Modified,
    Kind,
    Created,
    /// A value read from each file (the app's extra columns); the number says which.
    /// Needs the values passed to [`OrderView::build_with`]; without them it is the name order.
    Extra(u8),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SortSpec {
    pub key: SortKey,
    pub descending: bool,
    pub dirs_first: bool,
    /// Split the rows into labelled groups by this property; the sort applies inside each group.
    pub group: Option<SortKey>,
}

impl Default for SortSpec {
    fn default() -> Self {
        Self {
            key: SortKey::Name,
            descending: false,
            dirs_first: true,
            group: None,
        }
    }
}

#[inline]
fn fold(c: u16) -> u32 {
    if c < 0x80 {
        (c as u8).to_ascii_lowercase() as u32
    } else if let Some(ch) = char::from_u32(c as u32) {
        ch.to_lowercase().next().unwrap_or(ch) as u32
    } else {
        c as u32
    }
}

#[inline]
fn is_digit(c: u16) -> bool {
    (b'0' as u16..=b'9' as u16).contains(&c)
}

/// Case-insensitive comparison where digit runs compare by numeric value,
/// so "file2" sorts before "file10".
pub fn natural_cmp(a: &[u16], b: &[u16]) -> Ordering {
    let (mut i, mut j) = (0, 0);
    while i < a.len() && j < b.len() {
        if is_digit(a[i]) && is_digit(b[j]) {
            let (si, sj) = (i, j);
            while i < a.len() && a[i] == b'0' as u16 {
                i += 1;
            }
            while j < b.len() && b[j] == b'0' as u16 {
                j += 1;
            }
            let (di, dj) = (i, j);
            while i < a.len() && is_digit(a[i]) {
                i += 1;
            }
            while j < b.len() && is_digit(b[j]) {
                j += 1;
            }
            let ord = (i - di).cmp(&(j - dj)).then_with(|| a[di..i].cmp(&b[dj..j]));
            if ord != Ordering::Equal {
                return ord;
            }
            // Same value: fewer leading zeros first, decided only if all else ties.
            let _ = (si, sj);
        } else {
            let ord = fold(a[i]).cmp(&fold(b[j]));
            if ord != Ordering::Equal {
                return ord;
            }
            i += 1;
            j += 1;
        }
    }
    (a.len() - i).cmp(&(b.len() - j)).then_with(|| a.cmp(b))
}

/// Returns entry indices in display order.
pub fn sorted_order(listing: &Listing, spec: SortSpec) -> Vec<u32> {
    sorted_order_with(listing, spec, None)
}

/// [`sorted_order`], with the values to sort by for [`SortKey::Extra`]: one per entry, in entry
/// order. Entries with no value come last in either direction.
pub fn sorted_order_with(listing: &Listing, spec: SortSpec, extra: Option<&[Vec<u16>]>) -> Vec<u32> {
    let extra = extra.filter(|values| values.len() == listing.len());
    let mut order: Vec<u32> = (0..listing.len() as u32).collect();
    let entries = listing.entries();
    order.sort_unstable_by(|&x, &y| {
        let (ex, ey) = (&entries[x as usize], &entries[y as usize]);
        if spec.dirs_first {
            // Folders stay on top regardless of direction.
            let d = ey.is_dir().cmp(&ex.is_dir());
            if d != Ordering::Equal {
                return d;
            }
        }
        let by_name = || natural_cmp(listing.name(x as usize), listing.name(y as usize));
        let primary = match spec.key {
            SortKey::Name => by_name(),
            SortKey::Size => ex.size.cmp(&ey.size),
            SortKey::Modified => ex.modified.cmp(&ey.modified),
            SortKey::Created => ex.created.cmp(&ey.created),
            SortKey::Kind => natural_cmp(listing.ext(x as usize), listing.ext(y as usize)),
            SortKey::Extra(_) => match extra {
                Some(values) => {
                    let (vx, vy) = (&values[x as usize], &values[y as usize]);
                    match (vx.is_empty(), vy.is_empty()) {
                        (true, true) => Ordering::Equal,
                        (true, false) => return Ordering::Greater,
                        (false, true) => return Ordering::Less,
                        (false, false) => natural_cmp(vx, vy),
                    }
                }
                None => Ordering::Equal,
            },
        };
        let primary = if spec.descending { primary.reverse() } else { primary };
        primary.then_with(by_name).then_with(|| x.cmp(&y))
    });
    order
}

/// Display order plus its inverse, for one sort and filter.
#[derive(Clone, Debug, Default)]
pub struct OrderView {
    /// Display row -> entry index, or [`GROUP_ROW`]` + n` for the heading of group `n`.
    pub order: Vec<u32>,
    /// Entry index -> display row, or `u32::MAX` when filtered out.
    pub pos: Vec<u32>,
    /// Group headings, in display order. Empty when the view is not grouped.
    pub groups: Vec<Group>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Group {
    pub label: String,
    pub count: u32,
}

pub const NOT_SHOWN: u32 = u32::MAX;
/// Values in `order` from here up (below [`NOT_SHOWN`]) are group headings, not entries.
pub const GROUP_ROW: u32 = 0xFFFF_0000;

const KB: u64 = 1024;
const MB: u64 = 1024 * KB;
const GB: u64 = 1024 * MB;
/// FILETIME ticks (100 ns) in a day.
const DAY: i64 = 24 * 60 * 60 * 10_000_000;

/// The group an entry belongs to: a rank that orders the groups, and the heading.
fn group_of(listing: &Listing, i: usize, key: SortKey, now: i64) -> (u32, String) {
    let entry = listing.entry(i);
    match key {
        SortKey::Name => match listing.name(i).first().and_then(|&c| char::from_u32(c as u32)) {
            Some(c) if c.is_ascii_digit() => (0, "0 \u{2013} 9".into()),
            Some(c) if c.is_alphabetic() => {
                let upper = c.to_uppercase().next().unwrap_or(c);
                (upper as u32 + 1, upper.to_string())
            }
            _ => (u32::MAX, "Other".into()),
        },
        SortKey::Kind if entry.is_dir() => (0, "Folders".into()),
        SortKey::Kind => {
            let ext = String::from_utf16_lossy(listing.ext(i))
                .trim_start_matches('.')
                .to_uppercase();
            if ext.is_empty() {
                (1, "Files without an extension".into())
            } else {
                // Ranked by the first letters so the groups come out in alphabetical order.
                let mut rank = 0u32;
                for c in ext.chars().chain(std::iter::repeat('\0')).take(3) {
                    rank = (rank << 8) | (c as u32).min(0xFF);
                }
                (rank + 2, format!("{ext} files"))
            }
        }
        SortKey::Size if entry.is_dir() => (0, "Folders".into()),
        SortKey::Size => match entry.size {
            0 => (1, "Empty".into()),
            s if s < 16 * KB => (2, "Tiny (under 16 KB)".into()),
            s if s < MB => (3, "Small (16 KB \u{2013} 1 MB)".into()),
            s if s < 128 * MB => (4, "Medium (1 \u{2013} 128 MB)".into()),
            s if s < GB => (5, "Large (128 MB \u{2013} 1 GB)".into()),
            _ => (6, "Huge (over 1 GB)".into()),
        },
        SortKey::Modified | SortKey::Created => match now
            - if key == SortKey::Created {
                entry.created
            } else {
                entry.modified
            } {
            age if age < DAY => (0, "Last 24 hours".into()),
            age if age < 7 * DAY => (1, "Last 7 days".into()),
            age if age < 30 * DAY => (2, "Last 30 days".into()),
            age if age < 365 * DAY => (3, "Last 12 months".into()),
            _ => (4, "Older".into()),
        },
        // Not offered as a grouping.
        SortKey::Extra(_) => (0, String::new()),
    }
}

/// Now as a FILETIME, the unit entries keep their times in.
pub fn filetime_now() -> i64 {
    const UNIX_EPOCH_TICKS: i64 = 116_444_736_000_000_000;
    let since = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    UNIX_EPOCH_TICKS + (since.as_nanos() / 100) as i64
}

/// Lower-cases text the same way name matching does.
pub fn fold_str(text: &str) -> Vec<u16> {
    text.encode_utf16().map(|c| fold(c) as u16).collect()
}

fn contains_folded(name: &[u16], needle: &[u16]) -> bool {
    if needle.is_empty() {
        return true;
    }
    if name.len() < needle.len() {
        return false;
    }
    let first = needle[0] as u32;
    (0..=name.len() - needle.len()).any(|i| {
        fold(name[i]) == first
            && name[i..i + needle.len()]
                .iter()
                .zip(needle)
                .all(|(&a, &b)| fold(a) == b as u32)
    })
}

/// True when `name` starts with the already folded `prefix`.
pub fn starts_with_folded(name: &[u16], prefix: &[u16]) -> bool {
    name.len() >= prefix.len() && name.iter().zip(prefix).all(|(&a, &b)| fold(a) == b as u32)
}

impl OrderView {
    /// `filter` must already be folded with [`fold_str`]; empty means no filter.
    pub fn build(listing: &Listing, spec: SortSpec, filter: &[u16]) -> Self {
        Self::build_with(listing, spec, filter, None)
    }

    /// [`OrderView::build`] with the per-entry values for [`SortKey::Extra`].
    pub fn build_with(listing: &Listing, spec: SortSpec, filter: &[u16], extra: Option<&[Vec<u16>]>) -> Self {
        let mut order = sorted_order_with(listing, spec, extra);
        if filter.iter().any(|&c| c == b'*' as u16 || c == b'?' as u16) {
            // A wildcard pattern matches the whole name: `*.txt`, `report-??.pdf`.
            let pattern = String::from_utf16_lossy(filter);
            order.retain(|&i| crate::archive::name_matches(&pattern, &listing.name_string(i as usize)));
        } else if !filter.is_empty() {
            order.retain(|&i| contains_folded(listing.name(i as usize), filter));
        }
        let mut groups = Vec::new();
        if let Some(key) = spec.group {
            order = grouped(listing, order, key, spec.descending && spec.key == key, &mut groups);
        }
        let mut pos = vec![NOT_SHOWN; listing.len()];
        for (row, &e) in order.iter().enumerate() {
            if e < GROUP_ROW {
                pos[e as usize] = row as u32;
            }
        }
        Self { order, pos, groups }
    }

    /// The heading shown on `row`, if that row is one.
    pub fn group_at(&self, row: usize) -> Option<&Group> {
        let value = *self.order.get(row)?;
        (value >= GROUP_ROW && value != NOT_SHOWN)
            .then(|| self.groups.get((value - GROUP_ROW) as usize))
            .flatten()
    }

    /// Entries shown, not counting headings.
    pub fn item_count(&self) -> usize {
        self.order.len() - self.groups.len()
    }
}

/// Splits an already sorted order into groups, keeping the order inside each, and puts a heading row before each.
fn grouped(listing: &Listing, order: Vec<u32>, key: SortKey, reversed: bool, groups: &mut Vec<Group>) -> Vec<u32> {
    let now = filetime_now();
    let mut keyed: Vec<(u32, u32)> = Vec::with_capacity(order.len());
    let mut labels: std::collections::BTreeMap<u32, String> = std::collections::BTreeMap::new();
    for &e in &order {
        let (rank, label) = group_of(listing, e as usize, key, now);
        labels.entry(rank).or_insert(label);
        keyed.push((rank, e));
    }
    // Stable: rows keep their sorted order inside a group.
    if reversed {
        keyed.sort_by_key(|&(rank, _)| std::cmp::Reverse(rank));
    } else {
        keyed.sort_by_key(|&(rank, _)| rank);
    }
    let mut out = Vec::with_capacity(keyed.len() + labels.len());
    let mut current = None;
    for (rank, e) in keyed {
        if current != Some(rank) {
            current = Some(rank);
            // Past the heading limit the rest simply joins the last group.
            if groups.len() < (NOT_SHOWN - GROUP_ROW) as usize {
                out.push(GROUP_ROW + groups.len() as u32);
                groups.push(Group {
                    label: labels.get(&rank).cloned().unwrap_or_default(),
                    count: 0,
                });
            }
        }
        if let Some(group) = groups.last_mut() {
            group.count += 1;
        }
        out.push(e);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::listing::ATTR_DIRECTORY;

    fn w(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    fn names(l: &Listing, order: &[u32]) -> Vec<String> {
        order.iter().map(|&i| l.name_string(i as usize)).collect()
    }

    #[test]
    fn groups_get_headings_and_keep_the_sort() {
        let mut l = Listing::new();
        l.push(&w("b.txt"), 5, 2, 0, 0);
        l.push(&w("zdir"), 0, 9, ATTR_DIRECTORY, 0);
        l.push(&w("a.txt"), 9, 1, 0, 0);
        l.push(&w("c.rs"), 0, 1, 0, 0);
        let spec = SortSpec {
            group: Some(SortKey::Kind),
            ..SortSpec::default()
        };
        let v = OrderView::build(&l, spec, &[]);
        let labels: Vec<&str> = v.groups.iter().map(|g| g.label.as_str()).collect();
        assert_eq!(labels, ["Folders", "RS files", "TXT files"]);
        assert_eq!(v.groups[2].count, 2);
        assert_eq!(v.order, [GROUP_ROW, 1, GROUP_ROW + 1, 3, GROUP_ROW + 2, 2, 0]);
        assert_eq!(v.item_count(), 4);
        assert_eq!(v.pos[2], 5);
        assert_eq!(v.group_at(2).map(|g| g.label.as_str()), Some("RS files"));
        assert!(v.group_at(1).is_none());
        // A wildcard filter matches whole names.
        let v = OrderView::build(&l, SortSpec::default(), &fold_str("*.TXT"));
        assert_eq!(names(&l, &v.order), ["a.txt", "b.txt"]);
        // A filter that leaves nothing in a group leaves no heading for it either.
        let v = OrderView::build(&l, spec, &fold_str("txt"));
        assert_eq!(v.groups.len(), 1);
    }

    #[test]
    fn natural_order() {
        let mut v = vec!["file10.txt", "File2.txt", "file1.txt", "a", "B", "file02.txt"];
        v.sort_by(|a, b| natural_cmp(&w(a), &w(b)));
        assert_eq!(v, ["a", "B", "file1.txt", "File2.txt", "file02.txt", "file10.txt"]);
    }

    #[test]
    fn natural_cmp_is_total_on_equal_values() {
        assert_ne!(natural_cmp(&w("a01"), &w("a1")), Ordering::Equal);
        assert_eq!(natural_cmp(&w("a1"), &w("a1")), Ordering::Equal);
        assert_eq!(
            natural_cmp(&w("a01"), &w("a1")),
            natural_cmp(&w("a1"), &w("a01")).reverse()
        );
    }

    #[test]
    fn dirs_first_and_direction() {
        let mut l = Listing::new();
        l.push(&w("b.txt"), 5, 2, 0, 0);
        l.push(&w("zdir"), 0, 9, ATTR_DIRECTORY, 0);
        l.push(&w("a.txt"), 9, 1, 0, 0);
        let o = sorted_order(&l, SortSpec::default());
        assert_eq!(names(&l, &o), ["zdir", "a.txt", "b.txt"]);
        let o = sorted_order(
            &l,
            SortSpec {
                key: SortKey::Size,
                descending: true,
                dirs_first: true,
                group: None,
            },
        );
        assert_eq!(names(&l, &o), ["zdir", "a.txt", "b.txt"]);
        let o = sorted_order(
            &l,
            SortSpec {
                key: SortKey::Modified,
                descending: false,
                dirs_first: false,
                group: None,
            },
        );
        assert_eq!(names(&l, &o), ["a.txt", "b.txt", "zdir"]);
    }

    #[test]
    fn filtered_view_and_inverse() {
        let mut l = Listing::new();
        l.push(&w("Report.txt"), 0, 0, 0, 0);
        l.push(&w("notes.md"), 0, 0, 0, 0);
        l.push(&w("old-REPORT.doc"), 0, 0, 0, 0);
        let v = OrderView::build(&l, SortSpec::default(), &fold_str("rePort"));
        assert_eq!(names(&l, &v.order), ["old-REPORT.doc", "Report.txt"]);
        assert_eq!(v.pos, [1, NOT_SHOWN, 0]);
        assert!(starts_with_folded(&w("Report.txt"), &fold_str("rep")));
    }
}
