use objc2_foundation::NSBundle;
use tauri::menu::{Menu, MenuItemKind};
use tauri::{AppHandle, Wry};

// Keep Tauri's native selectors, shortcuts, About metadata and special submenu IDs.
pub fn localized(app: &AppHandle) -> tauri::Result<Menu<Wry>> {
    let menu = Menu::default(app)?;
    let languages = NSBundle::mainBundle().preferredLocalizations();
    let Some(language) = languages.firstObject() else {
        return Ok(menu);
    };
    let language = language.to_string();
    let Some(column) = LANGUAGES.iter().position(|&id| id == language) else {
        return Ok(menu);
    };
    for item in menu.items()? {
        let MenuItemKind::Submenu(submenu) = item else {
            continue;
        };
        if let Some(title) = translate(&submenu.text()?, column) {
            submenu.set_text(title)?;
        }
        for item in submenu.items()? {
            if let MenuItemKind::Predefined(command) = item {
                if let Some(title) = translate(&command.text()?, column) {
                    command.set_text(title)?;
                }
            }
        }
    }
    Ok(menu)
}

const LANGUAGES: [&str; 7] = ["zh-Hans", "zh-Hant", "ja", "ko", "fr", "de", "es"];

#[rustfmt::skip]
fn translate(title: &str, column: usize) -> Option<&'static str> {
    // The process name in development can differ from the bundle's display name.
    let labels: [&str; LANGUAGES.len()] = match title.replace('&', "").as_str() {
        "File" => ["文件", "檔案", "ファイル", "파일", "Fichier", "Ablage", "Archivo"],
        "Edit" => ["编辑", "編輯", "編集", "편집", "Édition", "Bearbeiten", "Edición"],
        "View" => ["显示", "顯示方式", "表示", "보기", "Présentation", "Darstellung", "Visualización"],
        "Window" => ["窗口", "視窗", "ウインドウ", "윈도우", "Fenêtre", "Fenster", "Ventana"],
        "Help" => ["帮助", "輔助說明", "ヘルプ", "도움말", "Aide", "Hilfe", "Ayuda"],
        "Services" => ["服务", "服務", "サービス", "서비스", "Services", "Dienste", "Servicios"],
        "Hide Others" => ["隐藏其他", "隱藏其他", "ほかを隠す", "기타 가리기", "Masquer les autres", "Andere ausblenden", "Ocultar el resto"],
        "About" | "About Rein" | "About rein-desktop" => ["关于 Rein", "關於 Rein", "Rein について", "Rein에 관하여", "À propos de Rein", "Über Rein", "Acerca de Rein"],
        "Hide" | "Hide Rein" | "Hide rein-desktop" => ["隐藏 Rein", "隱藏 Rein", "Rein を隠す", "Rein 가리기", "Masquer Rein", "Rein ausblenden", "Ocultar Rein"],
        "Quit" | "Quit Rein" | "Quit rein-desktop" => ["退出 Rein", "結束 Rein", "Rein を終了", "Rein 종료", "Quitter Rein", "Rein beenden", "Salir de Rein"],
        "Close Window" => ["关闭窗口", "關閉視窗", "ウインドウを閉じる", "윈도우 닫기", "Fermer la fenêtre", "Fenster schließen", "Cerrar ventana"],
        "Undo" => ["撤销", "還原", "取り消す", "실행 취소", "Annuler", "Widerrufen", "Deshacer"],
        "Redo" => ["重做", "重做", "やり直す", "실행 복귀", "Rétablir", "Wiederholen", "Rehacer"],
        "Cut" => ["剪切", "剪下", "カット", "오려두기", "Couper", "Ausschneiden", "Cortar"],
        "Copy" => ["拷贝", "拷貝", "コピー", "복사하기", "Copier", "Kopieren", "Copiar"],
        "Paste" => ["粘贴", "貼上", "ペースト", "붙여넣기", "Coller", "Einsetzen", "Pegar"],
        "Select All" => ["全选", "全選", "すべてを選択", "모두 선택", "Tout sélectionner", "Alles auswählen", "Seleccionar todo"],
        "Toggle Full Screen" => ["切换全屏幕", "切換全螢幕", "フルスクリーン切り替え", "전체 화면 전환", "Basculer en plein écran", "Vollbild umschalten", "Alternar pantalla completa"],
        "Minimize" => ["最小化", "縮到最小", "しまう", "최소화", "Placer dans le Dock", "Im Dock ablegen", "Minimizar"],
        "Zoom" => ["缩放", "縮放", "拡大／縮小", "확대/축소", "Zoom", "Zoomen", "Zoom"],
        _ => return None,
    };
    Some(labels[column])
}

#[test]
fn localizes_native_titles_and_leaves_unknown_items_alone() {
    assert_eq!(translate("File", 0), Some("文件"));
    assert_eq!(translate("File", 1), Some("檔案"));
    assert_eq!(translate("Select &All", 0), Some("全选"));
    assert_eq!(translate("About rein-desktop", 0), Some("关于 Rein"));
    assert_eq!(translate("Rein", 0), None);
}
