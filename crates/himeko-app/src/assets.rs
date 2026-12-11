//! The app's assets: GPUI Kit's default component icons, plus the few other Lucide icons the app
//! uses (only those are embedded, not the whole catalog).

use std::borrow::Cow;

use gpui_kit::{AssetSource, SharedString};

gpui_kit::assets::icon_assets!(
    ExtraIcons,
    [
        AppWindow,
        Archive,
        ShieldAlert,
        CornerDownLeft,
        Mail,
        Terminal,
        TriangleAlert,
        User,
        ArrowDownToLine,
        ArrowUpFromLine,
        Boxes,
        Brush,
        CalendarClock,
        ChevronsUpDown,
        Minimize2,
        Moon,
        Rows3,
        Sparkles,
        Columns3,
        LayoutDashboard,
        Palette,
        SunMoon,
        Cloud,
        CloudDownload,
        FilePenLine,
        FolderGit2,
        GitBranch,
        GitBranchPlus,
        GitCommitHorizontal,
        Settings,
        Tag,
        Gauge,
        FileCode,
        Pin,
        Github,
        CircleUser,
        FolderDown,
        Image,
        PaintBucket,
        KeyRound,
        Signature,
        BadgeCheck,
        CircleFadingArrowUp,
        RefreshCw,
        Globe,
        Pilcrow,
        ArrowLeftRight,
        UnfoldVertical,
        FileDiff
    ]
);

pub struct AppAssets;

impl AssetSource for AppAssets {
    fn load(&self, path: &str) -> gpui_kit::Result<Option<Cow<'static, [u8]>>> {
        match ExtraIcons.load(path)? {
            Some(bytes) => Ok(Some(bytes)),
            None => gpui_kit::assets::Assets.load(path),
        }
    }

    fn list(&self, path: &str) -> gpui_kit::Result<Vec<SharedString>> {
        let mut paths = gpui_kit::assets::Assets.list(path)?;
        paths.extend(ExtraIcons.list(path)?);
        paths.sort();
        paths.dedup();
        Ok(paths)
    }
}
