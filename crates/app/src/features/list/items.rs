//! The day headings of the thread list: which item of the list is which row,
//! and where a row stands.

use std::{ops::Range, rc::Rc};

use chrono::Local;
use gpui_kit::{px, size, Pixels, SharedString, Size};
use tidemail_db::types::ThreadRow;

use super::{Layout, HEADING};
use crate::format;

#[derive(Debug, Clone, PartialEq)]
pub enum Item {
    Heading(SharedString),
    /// Index of a row.
    Row(usize),
}

#[derive(Default)]
pub struct Items {
    list: Vec<Item>,
    /// The item of each row.
    of_row: Vec<usize>,
    /// Of each item; the width is that of the list.
    sizes: Rc<Vec<Size<Pixels>>>,
    row_height: f32,
    heading_height: f32,
}

impl Items {
    /// The items of `rows`, which are the newest first.
    pub fn of(rows: &[ThreadRow], layout: Layout) -> Self {
        let now = Local::now();
        let groups = rows.iter().map(|r| match layout.headings {
            true => Some(format::day_group(r.last_date, now)),
            false => None,
        });
        Self::new(groups, layout.row_height, HEADING * layout.text_scale)
    }

    /// `groups` has the heading each row stands under, if it has one.
    fn new(
        groups: impl Iterator<Item = Option<SharedString>>,
        row_height: f32,
        heading_height: f32,
    ) -> Self {
        let (mut list, mut of_row, mut last) = (Vec::new(), Vec::new(), None);
        for (row, group) in groups.enumerate() {
            if last != group {
                list.extend(group.clone().map(Item::Heading));
                last = group;
            }
            of_row.push(list.len());
            list.push(Item::Row(row));
        }
        let height = |item: &Item| match item {
            Item::Heading(_) => heading_height,
            Item::Row(_) => row_height,
        };
        let sizes = Rc::new(list.iter().map(|i| size(px(0.), px(height(i)))).collect());
        Self { list, of_row, sizes, row_height, heading_height }
    }

    pub fn get(&self, item: usize) -> &Item {
        &self.list[item]
    }

    /// Each item and its top in the list, in px.
    pub fn tops(&self) -> impl Iterator<Item = (&Item, f32)> {
        let mut top = 0.;
        self.list.iter().zip(self.sizes.iter()).map(move |(item, size)| {
            let at = top;
            top += f32::from(size.height);
            (item, at)
        })
    }

    pub fn sizes(&self) -> Rc<Vec<Size<Pixels>>> {
        self.sizes.clone()
    }

    /// How many rows stand before `item`.
    pub fn rows_before(&self, item: usize) -> usize {
        self.of_row.partition_point(|i| *i < item)
    }

    /// Height of all items, in px.
    pub fn height(&self) -> f32 {
        let headings = self.list.len() - self.of_row.len();
        self.of_row.len() as f32 * self.row_height + headings as f32 * self.heading_height
    }

    /// Top and bottom of `row` in the list, in px. The first row of a group
    /// has its heading with it.
    pub fn span(&self, row: usize) -> Range<f32> {
        let item = self.of_row[row];
        let headings = item - row;
        let top = row as f32 * self.row_height + headings as f32 * self.heading_height;
        let first = item > 0 && matches!(self.list[item - 1], Item::Heading(_));
        top - if first { self.heading_height } else { 0. }..top + self.row_height
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn items(groups: &[&'static str]) -> Items {
        Items::new(groups.iter().map(|g| Some(SharedString::from(*g))), 60., 30.)
    }

    #[test]
    fn a_heading_stands_before_each_group() {
        let i = items(&["Today", "Today", "Yesterday", "May"]);
        let heading = |t: &'static str| Item::Heading(t.into());
        assert_eq!(
            i.list,
            [
                heading("Today"),
                Item::Row(0),
                Item::Row(1),
                heading("Yesterday"),
                Item::Row(2),
                heading("May"),
                Item::Row(3),
            ]
        );
        let heights: Vec<f32> = i.sizes().iter().map(|s| s.height.into()).collect();
        assert_eq!(heights, [30., 60., 60., 30., 60., 30., 60.]);
        assert_eq!(i.height(), 330.);
        let tops: Vec<f32> = i.tops().map(|(_, top)| top).collect();
        assert_eq!(tops, [0., 30., 90., 150., 180., 240., 270.]);
        // Back from the items to the rows.
        let before: Vec<usize> = (0..=7).map(|item| i.rows_before(item)).collect();
        assert_eq!(before, [0, 0, 1, 2, 2, 3, 3, 4]);
    }

    #[test]
    fn the_first_row_of_a_group_has_its_heading_with_it() {
        let i = items(&["Today", "Today", "Yesterday"]);
        assert_eq!(i.span(0), 0. ..90.);
        assert_eq!(i.span(1), 90. ..150.);
        assert_eq!(i.span(2), 150. ..240.);
    }

    #[test]
    fn an_empty_list_and_a_list_without_groups_have_no_heading() {
        let i = items(&[]);
        assert!(i.list.is_empty() && i.sizes().is_empty());
        assert_eq!(i.rows_before(0), 0);
        let i = Items::new([None, None].into_iter(), 60., 30.);
        assert_eq!(i.list, [Item::Row(0), Item::Row(1)]);
        assert_eq!((i.height(), i.span(0), i.rows_before(1)), (120., 0. ..60., 1));
    }
}
