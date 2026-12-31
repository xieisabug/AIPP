use super::*;

#[test]
fn test_cua_screen_references_are_labeled_and_current_frame_is_last() {
    let references = [(1, Arc::from("first")), (3, Arc::from("third"))];
    let messages = build_rolling_messages(&VecDeque::new(), "当前 N=2", "current", None, &references);
    let parts = messages[0].content.parts();
    assert_eq!(parts.len(), 6);
    for (index, (number, jpeg)) in references.iter().enumerate() {
        let label = parts[index * 2].as_text().unwrap();
        assert!(label.contains(&format!("N={number}")) && label.contains("不可据此操作"));
        let url = parts[index * 2 + 1].as_binary().unwrap().clone().into_url();
        assert!(url.ends_with(jpeg.as_ref()));
    }
    assert_eq!(parts[4].as_text(), Some("当前 N=2"));
    assert!(parts[5].as_binary().unwrap().clone().into_url().ends_with("current"));
}
