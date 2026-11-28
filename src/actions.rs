use gpui::actions;

// アプリ全体で処理するアクション
actions!(
    mdview,
    [
        NewWindow,
        OpenFile,
        ShowHome,
        Quit,
        HistorySettings,
        ThemeDark,
        ThemeLight,
        ThemeAuto,
        LocaleEn,
        LocaleJa,
        LocaleCustom,
        About,
        CloseWindow,
        AlwaysOnTop,
        Hide,
        HideOthers,
        ShowAll,
    ]
);

// ドキュメントウィンドウで処理するアクション
actions!(
    mdview_doc,
    [
        Save,
        SaveAs,
        Reload,
        ExportPdf,
        ExportHtml,
        Print,
        CopyMarkdown,
        CopyHtml,
        CopyPlainText,
        Find,
        FindReplace,
        FindNext,
        FindPrev,
        CloseFind,
        TagAdd,
        TagEdit,
        FontIncrease,
        FontDecrease,
        ModeView,
        ModeEdit,
        ModeSplit,
        DocUndo,
        DocRedo,
    ]
);
