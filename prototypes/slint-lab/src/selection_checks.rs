// Exercise the same layout and selection path without changing the OS clipboard.
#[cfg(not(target_os = "android"))]
pub fn check_mixed(win: &slint::Window) {
    let root = WindowInner::from_pub(win).window_item_rc().unwrap();
    let nodes = text_nodes(&root);
    let locate = |needle: &str| nodes.iter().find(|n| raw(n).contains(needle));
    let Some(a) = locate("表面越平") else {
        eprintln!("mixed selection fixture absent");
        return;
    };
    let b = locate("假定空气").unwrap();
    let mut s = Selection::default();
    let p = position(a) + LogicalPoint::new(0., 2.).to_vector();
    let q = position(b)
        + LogicalPoint::new(b.geometry().width(), b.geometry().height() - 1.).to_vector();
    s.update(win, p.x, p.y, true);
    s.update(win, q.x, q.y, false);
    assert!(
        s.copied.contains(r"$f_1=74\,\mathrm{mm}$")
            && s.copied.contains("focal_length(r)")
            && s.copied.contains("\n假定空气")
    );
    let expected = s.copied.clone();
    s.update(win, q.x, q.y, true);
    s.update(win, p.x, p.y, false);
    assert_eq!(s.copied, expected);
    s.update(win, p.x, p.y, true);
    eprintln!("mixed selection forward/reverse OK");
}
#[cfg(not(target_os = "android"))]
pub fn check_displays(win: &slint::Window) {
    let root = WindowInner::from_pub(win).window_item_rc().unwrap();
    let mut checked = 0;
    for node in text_nodes(&root) {
        let src = raw(&node);
        if !src.starts_with("$$") || !(src.contains("pmatrix") || src.contains(r"\int")) {
            continue;
        }
        let mut s = Selection::default();
        let p = position(&node) + LogicalPoint::new(2., node.geometry().height() * 0.5).to_vector();
        let right = p.x + node.geometry().width() - 4.;
        s.update(win, p.x, p.y, true);
        s.update(win, right, p.y, false);
        assert_eq!(s.copied, src);
        s.update(win, right, p.y, true);
        s.update(win, p.x, p.y, false);
        assert_eq!(s.copied, src);
        s.update(win, p.x, p.y, true);
        checked += 1;
    }
    assert_eq!(checked, 2);
    eprintln!("display selection both ways OK {:?}", win.size());
}
