//! Mac의 메뉴 막대. 이 메뉴가 있어야 창에서 복사, 붙여넣기, 종료 단축키가 듣는다.
use crate::lang::tr;
use muda::{Menu, PredefinedMenuItem as Item, Submenu};

/// 돌려준 값을 버리면 메뉴도 사라진다.
pub fn install() -> muda::Result<Menu> {
    let app = Submenu::with_items("Knoll", true, &[
        &Item::hide(Some(tr("Knoll 가리기", "Hide Knoll"))),
        &Item::hide_others(Some(tr("기타 가리기", "Hide Others"))),
        &Item::show_all(Some(tr("모두 보기", "Show All"))),
        &Item::separator(),
        &Item::quit(Some(tr("Knoll 종료", "Quit Knoll"))),
    ])?;
    let edit = Submenu::with_items(tr("편집", "Edit"), true, &[
        &Item::undo(Some(tr("실행 취소", "Undo"))),
        &Item::redo(Some(tr("실행 복귀", "Redo"))),
        &Item::separator(),
        &Item::cut(Some(tr("오려두기", "Cut"))),
        &Item::copy(Some(tr("복사하기", "Copy"))),
        &Item::paste(Some(tr("붙여넣기", "Paste"))),
        &Item::select_all(Some(tr("전체 선택", "Select All"))),
    ])?;
    let window = Submenu::with_items(tr("윈도우", "Window"), true, &[
        &Item::minimize(Some(tr("최소화", "Minimize"))),
        &Item::close_window(Some(tr("닫기", "Close"))),
    ])?;
    let menu = Menu::with_items(&[&app, &edit, &window])?;
    menu.init_for_nsapp();
    Ok(menu)
}
