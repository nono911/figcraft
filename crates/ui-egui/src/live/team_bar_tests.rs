use crate::live_tests::{Harness, has_text, text_center, texts};
use serde_json::json;

#[test]
fn team_avatars_move_to_the_bar_and_overflow_keeps_offline_names() {
    let (mut h, _) = Harness::new();
    h.app.ui.offline.status = "hosting".into();
    h.app.set_team_peers(vec![json!({"peer":"a","name":"Mira Vale","page":"1"})]);
    h.app.set_team_names(vec!["Mira Vale".into(), "Lee Gray".into()]);
    h.app.ui.right_width = 360.0;
    let shapes = h.frames(4);
    let panel = h.app.ui.right_panel_rect.unwrap();
    for initials in ["MV", "LG"] {
        assert!(panel.contains(text_center(&shapes, initials)));
        assert_eq!(texts(&shapes).iter().filter(|(text, _, _)| text == initials).count(), 1);
    }

    h.app.set_team_names((0..12).map(|n| format!("Person {n}")).collect());
    let shapes = h.frames(3);
    let count = texts(&shapes).into_iter().find(|(text, pos, _)| panel.contains(*pos) && text.starts_with('+')).unwrap().0;
    h.click(text_center(&shapes, &count));
    let shapes = h.frames(4);
    assert!(has_text(&shapes, "Mira Vale · Online"));
    assert!(has_text(&shapes, "Person 0 · Offline"));
}
