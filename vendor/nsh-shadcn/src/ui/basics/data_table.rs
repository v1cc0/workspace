//! [`DataTableState`]: the state behind shadcn/ui's Data Table
//! (`data-table-demo.tsx`, the `data-table` docs page), which shadcn builds
//! from its [`Table`](super::Table) parts and TanStack Table. Data Table has
//! no classes of its own: an app draws it with Table, Checkbox,
//! DropdownMenu, Input and Button, and keeps this headless state in a
//! signal, as shadcn's demo keeps TanStack's.
//!
//! It is the part of TanStack Table the demo uses, on rows the app
//! describes with [`DataTableRow`]: a sort by one column, text filters by
//! column, hidden columns, selected rows (by id) and pages. The row model
//! is TanStack's: the rows filtered, then sorted, then a page of them.
//!
//! Where it differs from TanStack Table:
//!
//! - One sort column, no multi-sort; text sorts as TanStack's
//!   `alphanumeric` (case-insensitive, runs of digits by value), numbers by
//!   value, missing values last.
//! - A filter is TanStack's `includesString` (case-insensitive substring);
//!   an empty filter is no filter.
//! - Changing a filter or the sort goes back to the first page, as
//!   TanStack's `autoResetPageIndex`.
//! - Checkbox has no `indeterminate` look (shadcn draws it as an unchecked
//!   box with the same check mark), so a select-all checkbox shows
//!   [`DataTableState::all_page_rows_selected`] only.

use std::cmp::Ordering;

use nsh_core::prelude::*;

/// A value of a row's column, which filters and sorts it.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub enum DataTableValue<'a> {
    /// Text: filtered by substring, sorted alphanumerically.
    Text(&'a str),
    /// A number: sorted by value, filtered by its decimal text.
    Number(f64),
    /// No value: never matches a filter, sorts last.
    None,
}

/// A row of a data table: its id and its columns' values.
pub trait DataTableRow {
    /// Who the row is, unique among the rows (TanStack's `getRowId`): the
    /// selection keeps it, so a row stays selected while it is filtered
    /// out, sorted elsewhere or on another page.
    fn id(&self) -> &str;
    /// The value of its column `column` (an accessor's key, `"email"`).
    fn value(&self, column: &str) -> DataTableValue<'_>;
}

/// Which way a column is sorted.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum SortDirection {
    /// Smallest first.
    #[default]
    Asc,
    /// Largest first.
    Desc,
}

/// TanStack Table's default page size.
const PAGE_SIZE: usize = 10;

/// The state of a data table: sort, filters, hidden columns, selected rows
/// and page (TanStack's `sorting`, `columnFilters`, `columnVisibility`,
/// `rowSelection` and `pagination`). Keep it in a signal and change it with
/// `state.update(|s| s.toggle_sorting("email", false))`; the methods that
/// take the rows compute TanStack's row models from it.
#[derive(Clone, Debug, PartialEq)]
pub struct DataTableState {
    sorting: Option<(SharedString, SortDirection)>,
    filters: Vec<(SharedString, SharedString)>,
    hidden: Vec<SharedString>,
    selected: Vec<SharedString>,
    page_index: usize,
    page_size: usize,
}

impl Default for DataTableState {
    fn default() -> Self {
        Self {
            sorting: None,
            filters: Vec::new(),
            hidden: Vec::new(),
            selected: Vec::new(),
            page_index: 0,
            page_size: PAGE_SIZE,
        }
    }
}

impl DataTableState {
    /// No sort, filter, hidden column or selection; the first page of 10
    /// rows.
    pub fn new() -> Self {
        Self::default()
    }

    /// The same with pages of `size` rows (at least 1).
    pub fn with_page_size(mut self, size: usize) -> Self {
        self.page_size = size.max(1);
        self
    }

    // ---- sorting ----

    /// The direction `column` is sorted in, if the table is sorted by it
    /// (`column.getIsSorted()`).
    pub fn sorted(&self, column: &str) -> Option<SortDirection> {
        self.sorting
            .as_ref()
            .filter(|(c, _)| c.as_ref() == column)
            .map(|(_, d)| *d)
    }

    /// Sorts by `column`, descending when `desc` (`column.toggleSorting(desc)`);
    /// shadcn's header passes whether it is sorted ascending, so presses go
    /// ascending, descending, ascending.
    pub fn toggle_sorting(&mut self, column: &str, desc: bool) {
        let direction = if desc {
            SortDirection::Desc
        } else {
            SortDirection::Asc
        };
        self.sorting = Some((SharedString::from(column.to_owned()), direction));
        self.page_index = 0;
    }

    /// No sort: the rows in their order.
    pub fn clear_sorting(&mut self) {
        self.sorting = None;
        self.page_index = 0;
    }

    // ---- filtering ----

    /// `column`'s filter text, empty when it has none
    /// (`column.getFilterValue()`).
    pub fn filter_value(&self, column: &str) -> &str {
        self.filters
            .iter()
            .find(|(c, _)| c.as_ref() == column)
            .map_or("", |(_, v)| v.as_ref())
    }

    /// Keeps the rows whose `column` holds `value`, ignoring case; an empty
    /// `value` removes the filter (`column.setFilterValue(value)`).
    pub fn set_filter_value(&mut self, column: &str, value: impl Into<SharedString>) {
        let value = value.into();
        self.filters.retain(|(c, _)| c.as_ref() != column);
        if !value.is_empty() {
            self.filters
                .push((SharedString::from(column.to_owned()), value));
        }
        self.page_index = 0;
    }

    // ---- column visibility ----

    /// Whether `column` shows (`column.getIsVisible()`): every column does
    /// until hidden.
    pub fn is_visible(&self, column: &str) -> bool {
        !self.hidden.iter().any(|c| c.as_ref() == column)
    }

    /// Shows or hides `column` (`column.toggleVisibility(visible)`).
    pub fn toggle_visibility(&mut self, column: &str, visible: bool) {
        self.hidden.retain(|c| c.as_ref() != column);
        if !visible {
            self.hidden.push(SharedString::from(column.to_owned()));
        }
    }

    // ---- row selection ----

    /// Whether the row `id` is selected (`row.getIsSelected()`).
    pub fn is_selected(&self, id: &str) -> bool {
        self.selected.iter().any(|s| s.as_ref() == id)
    }

    /// Selects or deselects the row `id` (`row.toggleSelected(selected)`).
    pub fn toggle_selected(&mut self, id: &str, selected: bool) {
        self.selected.retain(|s| s.as_ref() != id);
        if selected {
            self.selected.push(SharedString::from(id.to_owned()));
        }
    }

    /// Selects or deselects every row of the page
    /// (`table.toggleAllPageRowsSelected(selected)`).
    pub fn toggle_all_page_rows_selected<T: DataTableRow>(&mut self, rows: &[T], selected: bool) {
        let ids: Vec<SharedString> = self
            .page_rows(rows)
            .iter()
            .map(|r| SharedString::from(r.id().to_owned()))
            .collect();
        for id in ids {
            self.toggle_selected(&id, selected);
        }
    }

    /// Whether the page has rows and every one is selected
    /// (`table.getIsAllPageRowsSelected()`).
    pub fn all_page_rows_selected<T: DataTableRow>(&self, rows: &[T]) -> bool {
        let page = self.page_rows(rows);
        !page.is_empty() && page.iter().all(|r| self.is_selected(r.id()))
    }

    /// Whether some but not all rows of the page are selected
    /// (`table.getIsSomePageRowsSelected()`).
    pub fn some_page_rows_selected<T: DataTableRow>(&self, rows: &[T]) -> bool {
        let page = self.page_rows(rows);
        let count = page.iter().filter(|r| self.is_selected(r.id())).count();
        count > 0 && count < page.len()
    }

    /// How many of the filtered rows are selected
    /// (`table.getFilteredSelectedRowModel().rows.length`).
    pub fn filtered_selected_count<T: DataTableRow>(&self, rows: &[T]) -> usize {
        self.filtered_rows(rows)
            .iter()
            .filter(|r| self.is_selected(r.id()))
            .count()
    }

    // ---- row models ----

    /// The rows the filters keep, sorted (TanStack's sorted row model of
    /// the filtered rows; `getFilteredRowModel().rows.length` is its
    /// length).
    pub fn filtered_rows<'a, T: DataTableRow>(&self, rows: &'a [T]) -> Vec<&'a T> {
        let mut kept: Vec<&T> = rows
            .iter()
            .filter(|row| {
                self.filters
                    .iter()
                    .all(|(column, query)| includes_string(row.value(column), query))
            })
            .collect();
        if let Some((column, direction)) = &self.sorting {
            // A stable sort: equal values keep the rows' order.
            kept.sort_by(|a, b| {
                let order = compare(a.value(column), b.value(column));
                match direction {
                    SortDirection::Asc => order,
                    SortDirection::Desc => order.reverse(),
                }
            });
        }
        kept
    }

    /// The rows of the current page (`table.getRowModel().rows`).
    pub fn page_rows<'a, T: DataTableRow>(&self, rows: &'a [T]) -> Vec<&'a T> {
        self.filtered_rows(rows)
            .into_iter()
            .skip(self.page_index * self.page_size)
            .take(self.page_size)
            .collect()
    }

    // ---- pagination ----

    /// The current page, from 0.
    pub fn page_index(&self) -> usize {
        self.page_index
    }

    /// Rows per page.
    pub fn page_size(&self) -> usize {
        self.page_size
    }

    /// How many pages the filtered rows make (`table.getPageCount()`), at
    /// least 1.
    pub fn page_count<T: DataTableRow>(&self, rows: &[T]) -> usize {
        self.filtered_rows(rows)
            .len()
            .div_ceil(self.page_size)
            .max(1)
    }

    /// Whether there is a page before (`table.getCanPreviousPage()`).
    pub fn can_previous_page(&self) -> bool {
        self.page_index > 0
    }

    /// Whether there is a page after (`table.getCanNextPage()`).
    pub fn can_next_page<T: DataTableRow>(&self, rows: &[T]) -> bool {
        self.page_index + 1 < self.page_count(rows)
    }

    /// The page before, if any (`table.previousPage()`).
    pub fn previous_page(&mut self) {
        self.page_index = self.page_index.saturating_sub(1);
    }

    /// The page after, if any (`table.nextPage()`).
    pub fn next_page<T: DataTableRow>(&mut self, rows: &[T]) {
        if self.can_next_page(rows) {
            self.page_index += 1;
        }
    }
}

/// TanStack's `includesString`: the value's text holds `query`, ignoring
/// case.
fn includes_string(value: DataTableValue<'_>, query: &str) -> bool {
    let query = query.to_lowercase();
    match value {
        DataTableValue::Text(text) => text.to_lowercase().contains(&query),
        DataTableValue::Number(n) => n.to_string().contains(&query),
        DataTableValue::None => false,
    }
}

/// The order of two values: numbers by value, text alphanumerically,
/// missing values last.
fn compare(a: DataTableValue<'_>, b: DataTableValue<'_>) -> Ordering {
    use DataTableValue::*;
    match (a, b) {
        (None, None) => Ordering::Equal,
        (None, _) => Ordering::Greater,
        (_, None) => Ordering::Less,
        (Number(a), Number(b)) => a.partial_cmp(&b).unwrap_or(Ordering::Equal),
        (Number(a), Text(b)) => alphanumeric(&a.to_string(), b),
        (Text(a), Number(b)) => alphanumeric(a, &b.to_string()),
        (Text(a), Text(b)) => alphanumeric(a, b),
    }
}

/// TanStack's `alphanumeric`: lowercase text in runs of digits and of
/// other characters, digit runs compared by value.
fn alphanumeric(a: &str, b: &str) -> Ordering {
    let (a, b) = (a.to_lowercase(), b.to_lowercase());
    let (mut a, mut b) = (chunks(&a), chunks(&b));
    loop {
        match (a.next(), b.next()) {
            (Option::None, Option::None) => return Ordering::Equal,
            (Option::None, _) => return Ordering::Less,
            (_, Option::None) => return Ordering::Greater,
            (Some(x), Some(y)) => {
                let order = match (x.parse::<u128>(), y.parse::<u128>()) {
                    (Ok(x), Ok(y)) => x.cmp(&y),
                    _ => x.cmp(y),
                };
                if order != Ordering::Equal {
                    return order;
                }
            }
        }
    }
}

/// `text` in runs of ASCII digits and of other characters.
fn chunks(text: &str) -> impl Iterator<Item = &str> {
    let mut rest = text;
    std::iter::from_fn(move || {
        let first = rest.chars().next()?;
        let digit = first.is_ascii_digit();
        let end = rest
            .char_indices()
            .find(|(_, c)| c.is_ascii_digit() != digit)
            .map_or(rest.len(), |(i, _)| i);
        let (chunk, tail) = rest.split_at(end);
        rest = tail;
        Some(chunk)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// shadcn's demo payments.
    struct Payment(&'static str, f64, &'static str, &'static str);

    impl DataTableRow for Payment {
        fn id(&self) -> &str {
            self.0
        }
        fn value(&self, column: &str) -> DataTableValue<'_> {
            match column {
                "amount" => DataTableValue::Number(self.1),
                "status" => DataTableValue::Text(self.2),
                "email" => DataTableValue::Text(self.3),
                _ => DataTableValue::None,
            }
        }
    }

    const DATA: [Payment; 5] = [
        Payment("m5gr84i9", 316.0, "success", "ken99@example.com"),
        Payment("3u1reuv4", 242.0, "success", "Abe45@example.com"),
        Payment("derv1ws0", 837.0, "processing", "Monserrat44@example.com"),
        Payment("5kma53ae", 874.0, "success", "Silas22@example.com"),
        Payment("bhqecj4p", 721.0, "failed", "carmella@example.com"),
    ];

    fn ids(rows: Vec<&Payment>) -> Vec<&str> {
        rows.into_iter().map(|r| r.0).collect()
    }

    #[test]
    fn filters_ignoring_case() {
        let mut s = DataTableState::new();
        s.set_filter_value("email", "MON");
        assert_eq!(ids(s.filtered_rows(&DATA)), ["derv1ws0"]);
        s.set_filter_value("email", "");
        assert_eq!(s.filtered_rows(&DATA).len(), 5);
        assert_eq!(s.filter_value("email"), "");
    }

    #[test]
    fn sorts_ascending_then_descending() {
        let mut s = DataTableState::new();
        s.toggle_sorting("email", s.sorted("email") == Some(SortDirection::Asc));
        assert_eq!(s.sorted("email"), Some(SortDirection::Asc));
        assert_eq!(
            ids(s.filtered_rows(&DATA)),
            ["3u1reuv4", "bhqecj4p", "m5gr84i9", "derv1ws0", "5kma53ae"]
        );
        s.toggle_sorting("email", s.sorted("email") == Some(SortDirection::Asc));
        assert_eq!(s.sorted("email"), Some(SortDirection::Desc));
        assert_eq!(ids(s.filtered_rows(&DATA))[0], "5kma53ae");
        s.toggle_sorting("amount", false);
        assert_eq!(s.sorted("email"), None);
        assert_eq!(ids(s.filtered_rows(&DATA))[0], "3u1reuv4");
    }

    #[test]
    fn alphanumeric_compares_digit_runs_by_value() {
        assert_eq!(alphanumeric("a9", "a10"), Ordering::Less);
        assert_eq!(alphanumeric("B", "a"), Ordering::Greater);
        assert_eq!(alphanumeric("abc", "ABC"), Ordering::Equal);
    }

    #[test]
    fn selects_rows_and_counts_the_filtered_ones() {
        let mut s = DataTableState::new();
        s.toggle_selected("m5gr84i9", true);
        s.toggle_selected("derv1ws0", true);
        assert!(s.some_page_rows_selected(&DATA));
        assert_eq!(s.filtered_selected_count(&DATA), 2);
        s.set_filter_value("email", "ken");
        assert_eq!(s.filtered_selected_count(&DATA), 1);
        assert!(s.all_page_rows_selected(&DATA));
        s.set_filter_value("email", "");
        s.toggle_all_page_rows_selected(&DATA, true);
        assert_eq!(s.filtered_selected_count(&DATA), 5);
        s.toggle_all_page_rows_selected(&DATA, false);
        assert_eq!(s.filtered_selected_count(&DATA), 0);
        assert!(!s.some_page_rows_selected(&DATA));
    }

    #[test]
    fn hides_and_shows_columns() {
        let mut s = DataTableState::new();
        assert!(s.is_visible("status"));
        s.toggle_visibility("status", false);
        assert!(!s.is_visible("status"));
        s.toggle_visibility("status", true);
        assert!(s.is_visible("status"));
    }

    #[test]
    fn pages() {
        let s = DataTableState::new();
        assert_eq!(s.page_count(&DATA), 1);
        assert!(!s.can_previous_page() && !s.can_next_page(&DATA));

        let mut s = DataTableState::new().with_page_size(2);
        assert_eq!(s.page_count(&DATA), 3);
        assert_eq!(ids(s.page_rows(&DATA)), ["m5gr84i9", "3u1reuv4"]);
        s.next_page(&DATA);
        s.next_page(&DATA);
        s.next_page(&DATA);
        assert_eq!(s.page_index(), 2);
        assert_eq!(ids(s.page_rows(&DATA)), ["bhqecj4p"]);
        assert!(s.can_previous_page() && !s.can_next_page(&DATA));
        // Select-all takes the page only.
        s.toggle_all_page_rows_selected(&DATA, true);
        assert_eq!(s.filtered_selected_count(&DATA), 1);
        // A filter goes back to the first page.
        s.set_filter_value("status", "success");
        assert_eq!(s.page_index(), 0);
        s.previous_page();
        assert_eq!(s.page_index(), 0);
    }
}
