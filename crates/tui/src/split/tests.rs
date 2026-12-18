use super::*;

/// A body as wide as a `u16` holds still lays the list out (its 40%
/// computed without overflow).
#[test]
fn the_widest_body_lays_out() {
    let title = Line::raw("Files");
    let [list, pane] = areas(Rect::new(0, 0, u16::MAX, 40), &rows(3), &title);
    assert_eq!(list.width, LIST_MIN_WIDTH);
    assert_eq!(pane.width, u16::MAX - LIST_MIN_WIDTH);
    let wide = vec![ListItem::new("x".repeat(40_000))];
    let [list, _] = areas(Rect::new(0, 0, u16::MAX, 40), &wide, &title);
    assert_eq!(list.width, 26_214, "at most 40%");
}

fn rows(n: usize) -> Vec<ListItem<'static>> {
    (0..n).map(|i| ListItem::new(format!("row {i}"))).collect()
}

#[test]
fn side_by_side_from_70_columns_else_above() {
    let title = Line::from("Files");
    let [list, pane] = areas(Rect::new(0, 0, 100, 30), &rows(3), &title);
    assert_eq!((list.width, pane.x), (24, 24), "the narrowest list");
    assert_eq!(list.height, 30);
    let [list, pane] = areas(Rect::new(0, 0, 60, 30), &rows(3), &title);
    assert_eq!((list.height, pane.y, list.width), (5, 5, 60));
    let wide = vec![ListItem::new("x".repeat(60))];
    let [list, _] = areas(Rect::new(0, 0, 100, 30), &wide, &title);
    assert_eq!(list.width, 40, "at most 40%");
}

#[test]
fn moves_are_clamped_and_report_a_change() {
    let mut list = ListState::default().with_selected(Some(0));
    assert!(!move_list(&mut list, 2, ListState::select_previous));
    assert!(move_list(&mut list, 2, ListState::select_next));
    assert!(!move_list(&mut list, 2, ListState::select_next));
    assert_eq!(list.selected(), Some(1));
    assert!(!move_list(&mut list, 0, ListState::select_next));
}

#[test]
fn a_click_maps_to_its_row() {
    let list = ListState::default();
    let rows = Rect::new(1, 1, 20, 5);
    assert_eq!(clicked(&list, rows, Position::new(2, 3), 9), Some(2));
    assert_eq!(
        clicked(&list, rows, Position::new(2, 3), 2),
        None,
        "under the last"
    );
    assert_eq!(
        clicked(&list, rows, Position::new(0, 3), 9),
        None,
        "on the border"
    );
}

#[test]
fn the_bar_is_reversed_with_colour_off() {
    assert!(
        selected(&Theme::plain())
            .add_modifier
            .contains(Modifier::REVERSED)
    );
}
