//! What of the playing file mpv has loaded: the ranges of its demuxer cache that play without
//! waiting (`demuxer-cache-state`'s `seekable-ranges`), for a seek bar.

use crate::ffi::*;
use std::ffi::{CStr, c_char};

/// Ordered, non-overlapping time ranges in seconds, at most [`Buffered::MAX_RANGES`] of them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Buffered {
    ranges: Vec<[f64; 2]>,
}

/// Raw ranges read from one node, before merging: mpv keeps ten at most.
const RAW_MAX: usize = 256;

impl Buffered {
    /// The most ranges kept; past it, the longest.
    pub const MAX_RANGES: usize = 16;
    /// A change smaller than this fraction of the video's length isn't worth a redraw: about a
    /// pixel of the widest seek bar.
    pub const STEPS: u32 = 2048;

    /// From ranges in any order, overlapping or not. Ranges that aren't finite or are empty are
    /// dropped, starts below zero clamped to it.
    pub fn new(ranges: impl IntoIterator<Item = [f64; 2]>) -> Self {
        let mut raw: Vec<[f64; 2]> = ranges
            .into_iter()
            .take(RAW_MAX)
            .filter(|[s, e]| s.is_finite() && e.is_finite())
            .map(|[s, e]| [s.max(0.0), e])
            .filter(|[s, e]| e > s)
            .collect();
        raw.sort_by(|a, b| a[0].total_cmp(&b[0]));
        let mut ranges: Vec<[f64; 2]> = Vec::with_capacity(raw.len());
        for r in raw {
            match ranges.last_mut() {
                Some(last) if r[0] <= last[1] => last[1] = last[1].max(r[1]),
                _ => ranges.push(r),
            }
        }
        if ranges.len() > Self::MAX_RANGES {
            ranges.sort_by(|a, b| (b[1] - b[0]).total_cmp(&(a[1] - a[0])));
            ranges.truncate(Self::MAX_RANGES);
            ranges.sort_by(|a, b| a[0].total_cmp(&b[0]));
        }
        Self { ranges }
    }

    pub fn ranges(&self) -> &[[f64; 2]] {
        &self.ranges
    }

    pub fn is_empty(&self) -> bool {
        self.ranges.is_empty()
    }

    /// The ranges on a bar `steps` long for a video `duration` seconds long, as `[from, to)` in
    /// steps: clipped to the bar, ranges that round to nothing dropped, ones that round to
    /// touching joined. Empty while the length is unknown.
    pub fn steps(&self, duration: Option<f64>, steps: u32) -> Vec<[u32; 2]> {
        let Some(length) = duration.filter(|d| d.is_finite() && *d > 0.0) else { return Vec::new() };
        let n = f64::from(steps);
        let at = |t: f64| (t / length * n).round().clamp(0.0, n) as u32;
        let mut out: Vec<[u32; 2]> = Vec::new();
        for &[s, e] in &self.ranges {
            let (from, to) = (at(s), at(e));
            if to <= from {
                continue;
            }
            match out.last_mut() {
                Some(last) if from <= last[1] => last[1] = last[1].max(to),
                _ => out.push([from, to]),
            }
        }
        out
    }
}

/// The ranges in a `demuxer-cache-state` node; none when it's missing or not the shape mpv
/// documents (a map whose `seekable-ranges` is an array of maps with `start` and `end`).
pub(crate) fn from_cache_state(node: &mpv_node) -> Buffered {
    let Some(ranges) = map_get(node, c"seekable-ranges").filter(|n| n.format == MPV_FORMAT_NODE_ARRAY) else {
        return Buffered::default();
    };
    let range = |r: &mpv_node| Some([number(map_get(r, c"start")?)?, number(map_get(r, c"end")?)?]);
    Buffered::new(list(ranges).0.iter().filter_map(range))
}

/// A node array's values, or a map's values and keys; nothing for any other node.
fn list(node: &mpv_node) -> (&[mpv_node], &[*mut c_char]) {
    if node.format != MPV_FORMAT_NODE_ARRAY && node.format != MPV_FORMAT_NODE_MAP {
        return (&[], &[]);
    }
    // SAFETY: an array or map node's `list` is the member set (client.h, mpv_node); it holds
    // `num` values and, for a map, `num` keys, which live as long as the node.
    unsafe {
        let Some(list) = node.u.list.as_ref() else { return (&[], &[]) };
        let num = usize::try_from(list.num).unwrap_or(0);
        if num == 0 || list.values.is_null() {
            return (&[], &[]);
        }
        let values = std::slice::from_raw_parts(list.values, num);
        let keys = if node.format == MPV_FORMAT_NODE_MAP && !list.keys.is_null() { std::slice::from_raw_parts(list.keys, num) } else { &[] };
        (values, keys)
    }
}

fn map_get<'a>(node: &'a mpv_node, key: &CStr) -> Option<&'a mpv_node> {
    let (values, keys) = list(node);
    // SAFETY: a map's keys are NUL-terminated strings that live as long as the node.
    keys.iter().zip(values).find(|(k, _)| !k.is_null() && unsafe { CStr::from_ptr(**k) } == key).map(|(_, v)| v)
}

fn number(node: &mpv_node) -> Option<f64> {
    // SAFETY: the member read is the one `format` says is set.
    unsafe {
        match node.format {
            MPV_FORMAT_DOUBLE => Some(node.u.double_),
            MPV_FORMAT_INT64 => Some(node.u.int64 as f64),
            _ => None,
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::ffi::{CString, c_int};

    // Nodes built here are leaked: a test's few bytes, and mpv's layout without an owner type.
    pub(crate) fn double(v: f64) -> mpv_node {
        mpv_node { u: mpv_node_u { double_: v }, format: MPV_FORMAT_DOUBLE }
    }

    fn node_list(format: c_int, values: Vec<mpv_node>, keys: *mut *mut c_char) -> mpv_node {
        let values = values.leak();
        let list = Box::leak(Box::new(mpv_node_list { num: values.len() as c_int, values: values.as_mut_ptr(), keys }));
        mpv_node { u: mpv_node_u { list }, format }
    }

    pub(crate) fn array(values: Vec<mpv_node>) -> mpv_node {
        node_list(MPV_FORMAT_NODE_ARRAY, values, std::ptr::null_mut())
    }

    pub(crate) fn map(entries: Vec<(&str, mpv_node)>) -> mpv_node {
        let (keys, values): (Vec<_>, Vec<_>) = entries.into_iter().unzip();
        let keys: Vec<*mut c_char> = keys.into_iter().map(|k| CString::new(k).expect("a test key").into_raw()).collect();
        node_list(MPV_FORMAT_NODE_MAP, values, keys.leak().as_mut_ptr())
    }

    /// A `demuxer-cache-state` node with these `seekable-ranges`.
    pub(crate) fn state(ranges: &[[f64; 2]]) -> mpv_node {
        let ranges = ranges.iter().map(|&[s, e]| map(vec![("start", double(s)), ("end", double(e))])).collect();
        map(vec![("cache-end", double(99.0)), ("bof-cached", double(1.0)), ("seekable-ranges", array(ranges))])
    }

    #[test]
    fn cache_state_nodes_read_as_ordered_ranges() {
        assert!(from_cache_state(&state(&[])).is_empty(), "no ranges");
        assert_eq!(from_cache_state(&state(&[[0.0, 12.5]])).ranges(), &[[0.0, 12.5]]);
        assert_eq!(
            from_cache_state(&state(&[[60.0, 75.0], [0.0, 20.0], [30.0, 40.0]])).ranges(),
            &[[0.0, 20.0], [30.0, 40.0], [60.0, 75.0]],
            "mpv lists them newest first"
        );
        assert_eq!(from_cache_state(&state(&[[0.0, 20.0], [19.5, 30.0], [5.0, 6.0]])).ranges(), &[[0.0, 30.0]], "overlapping ones join");
    }

    #[test]
    fn malformed_cache_state_means_no_ranges() {
        assert!(from_cache_state(&double(1.0)).is_empty(), "not a map");
        assert!(from_cache_state(&map(vec![("cache-end", double(3.0))])).is_empty(), "no seekable-ranges");
        assert!(from_cache_state(&map(vec![("seekable-ranges", double(3.0))])).is_empty(), "seekable-ranges not an array");
        let partial = map(vec![("seekable-ranges", array(vec![map(vec![("start", double(1.0))]), double(2.0)]))]);
        assert!(from_cache_state(&partial).is_empty(), "a range without an end, a range that isn't a map");
        let int = mpv_node { u: mpv_node_u { int64: 8 }, format: MPV_FORMAT_INT64 };
        let ints = map(vec![("seekable-ranges", array(vec![map(vec![("start", double(2.0)), ("end", int)])]))]);
        assert_eq!(from_cache_state(&ints).ranges(), &[[2.0, 8.0]], "an integer time still reads");
        let empty = mpv_node { u: mpv_node_u { list: std::ptr::null_mut() }, format: MPV_FORMAT_NODE_MAP };
        assert!(from_cache_state(&empty).is_empty(), "a map without its list");
    }

    #[test]
    fn absurd_ranges_are_dropped_or_bounded() {
        let b = Buffered::new([[f64::NAN, 3.0], [1.0, f64::INFINITY], [5.0, 4.0], [7.0, 7.0], [-3.0, 2.0], [1e300, 2e300]]);
        assert_eq!(b.ranges(), &[[0.0, 2.0], [1e300, 2e300]], "only finite, non-empty ranges; negative starts at zero");
        let many = Buffered::new((0..100_000).map(|i| [f64::from(i) * 2.0, f64::from(i) * 2.0 + 1.0 + f64::from(i % 7) * 0.1]));
        assert_eq!(many.ranges().len(), Buffered::MAX_RANGES, "a pathological stream can't grow it without bound");
        assert!(many.ranges().windows(2).all(|w| w[0][1] < w[1][0]), "still ordered and apart");
    }

    #[test]
    fn ranges_land_on_the_bar_clipped_to_its_ends() {
        let b = Buffered::new([[0.0, 30.0], [90.0, 120.0], [150.0, 400.0]]);
        assert_eq!(b.steps(Some(180.0), 180), vec![[0, 30], [90, 120], [150, 180]], "past the end clips to it");
        assert_eq!(b.steps(Some(180.0), 6), vec![[0, 1], [3, 4], [5, 6]]);
        assert_eq!(b.steps(None, 180), Vec::<[u32; 2]>::new(), "no length, no bar");
        assert_eq!(b.steps(Some(0.0), 180), Vec::<[u32; 2]>::new());
        let tiny = Buffered::new([[10.0, 10.01], [10.4, 20.0], [20.2, 30.0]]);
        assert_eq!(tiny.steps(Some(100.0), 10), vec![[1, 3]], "a sliver rounds away, ranges that round to touching join");
        assert_eq!(Buffered::new([[0.0, 100.0]]).steps(Some(100.0), Buffered::STEPS), vec![[0, Buffered::STEPS]], "the whole bar");
    }

    #[test]
    fn only_a_visible_change_counts() {
        let shown = |end: f64| Buffered::new([[0.0, end]]).steps(Some(2048.0), Buffered::STEPS);
        assert_eq!(shown(100.2), shown(100.4), "under a step: no redraw");
        assert_ne!(shown(100.2), shown(101.2), "a step: redraw");
    }
}
