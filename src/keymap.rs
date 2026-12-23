use crossterm::event::KeyCode;
use serde::{Deserialize, Serialize};
use std::str::FromStr;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum KeymapPreset {
    #[default]
    Vim,
    Plain,
}

impl KeymapPreset {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Vim => "vim",
            Self::Plain => "plain",
        }
    }
}

impl FromStr for KeymapPreset {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let normalized = s.trim().to_ascii_lowercase();
        match normalized.as_str() {
            "vim" | "default" => Ok(Self::Vim),
            "plain" | "non-vim" | "nonvim" => Ok(Self::Plain),
            _ => Err(format!(
                "unknown keymap preset '{s}' (expected 'vim' or 'plain')"
            )),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyContext {
    List,
    Comments,
    Article,
    Search,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyAction {
    ToggleHelp,
    ToggleProfiling,
    ToggleNavMode,
    CycleTheme,
    ToggleDensity,
    ToggleSplitPane,
    CopyLink,
    Quit,
    Escape,
    MoveDown,
    MoveUp,
    JumpTop,
    JumpBottom,
    Refresh,
    NextPage,
    PrevPage,
    CycleFeed,
    /// Jump directly to a numbered feed tab; index into `api::TAB_FEEDS`.
    SelectFeed(u8),
    ToggleHideRead,
    ToggleBookmark,
    ToggleBookmarksView,
    OpenComments,
    OpenArticle,
    ToggleImageLightbox,
    ToggleImages,
    OpenLinkPicker,
    StartGlobalSearch,
    PreviewScrollDown,
    PreviewScrollUp,
    OpenStoryLink,
    OpenCommentsThread,
    OpenCommentPermalink,
    ToggleCommentCollapse,
    NextRootComment,
    PrevRootComment,
    ParentComment,
    StartSearch,
    NextMatch,
    NextHighScore,
    SearchCancel,
    SearchApply,
    SearchBackspace,
}

#[derive(Debug, Clone, Copy)]
pub struct Keymap {
    preset: KeymapPreset,
}

impl Keymap {
    pub fn new(preset: KeymapPreset) -> Self {
        Self { preset }
    }

    pub fn preset(self) -> KeymapPreset {
        self.preset
    }

    pub fn action_for(self, context: KeyContext, code: KeyCode) -> Option<KeyAction> {
        if context == KeyContext::Search {
            return match self.preset {
                KeymapPreset::Vim => Self::vim_action(context, code),
                KeymapPreset::Plain => Self::plain_action(context, code),
            };
        }
        Self::global_action(code).or_else(|| match self.preset {
            KeymapPreset::Vim => Self::vim_action(context, code),
            KeymapPreset::Plain => Self::plain_action(context, code),
        })
    }

    fn global_action(code: KeyCode) -> Option<KeyAction> {
        match code {
            KeyCode::Char('?') | KeyCode::F(1) => Some(KeyAction::ToggleHelp),
            KeyCode::Char('p') => Some(KeyAction::ToggleProfiling),
            KeyCode::Char('m') => Some(KeyAction::ToggleNavMode),
            KeyCode::Char('T') => Some(KeyAction::CycleTheme),
            KeyCode::Char('q') => Some(KeyAction::Quit),
            KeyCode::Esc | KeyCode::Backspace => Some(KeyAction::Escape),
            KeyCode::Char('o') => Some(KeyAction::OpenStoryLink),
            KeyCode::Char('b') => Some(KeyAction::OpenCommentsThread),
            KeyCode::Char('y') => Some(KeyAction::CopyLink),
            _ => None,
        }
    }

    fn vim_action(context: KeyContext, code: KeyCode) -> Option<KeyAction> {
        match context {
            KeyContext::Article => match code {
                KeyCode::Char('j') | KeyCode::Down => Some(KeyAction::MoveDown),
                KeyCode::Char('k') | KeyCode::Up => Some(KeyAction::MoveUp),
                KeyCode::Char('g') | KeyCode::Home => Some(KeyAction::JumpTop),
                KeyCode::Char('G') | KeyCode::End => Some(KeyAction::JumpBottom),
                KeyCode::Char('r') | KeyCode::F(5) => Some(KeyAction::Refresh),
                KeyCode::PageDown | KeyCode::Char(' ') => Some(KeyAction::NextPage),
                KeyCode::PageUp => Some(KeyAction::PrevPage),
                KeyCode::Char('/') | KeyCode::F(3) => Some(KeyAction::StartSearch),
                KeyCode::Char('n') | KeyCode::F(4) => Some(KeyAction::NextMatch),
                KeyCode::Char('i') => Some(KeyAction::ToggleImageLightbox),
                KeyCode::Char('I') => Some(KeyAction::ToggleImages),
                KeyCode::Char('L') => Some(KeyAction::OpenLinkPicker),
                _ => None,
            },
            KeyContext::Search => match code {
                KeyCode::Esc => Some(KeyAction::SearchCancel),
                KeyCode::Enter => Some(KeyAction::SearchApply),
                KeyCode::Backspace => Some(KeyAction::SearchBackspace),
                _ => None,
            },
            KeyContext::List => match code {
                KeyCode::Char('j') | KeyCode::Down => Some(KeyAction::MoveDown),
                KeyCode::Char('k') | KeyCode::Up => Some(KeyAction::MoveUp),
                KeyCode::Char('g') | KeyCode::Home => Some(KeyAction::JumpTop),
                KeyCode::Char('G') | KeyCode::End => Some(KeyAction::JumpBottom),
                KeyCode::Char('r') | KeyCode::F(5) => Some(KeyAction::Refresh),
                KeyCode::Char(']') | KeyCode::PageDown => Some(KeyAction::NextPage),
                KeyCode::Char('[') | KeyCode::PageUp => Some(KeyAction::PrevPage),
                KeyCode::Tab => Some(KeyAction::CycleFeed),
                KeyCode::Char('1') => Some(KeyAction::SelectFeed(0)),
                KeyCode::Char('2') => Some(KeyAction::SelectFeed(1)),
                KeyCode::Char('3') => Some(KeyAction::SelectFeed(2)),
                KeyCode::Char('4') => Some(KeyAction::SelectFeed(3)),
                KeyCode::Char('5') => Some(KeyAction::SelectFeed(4)),
                KeyCode::Char('6') => Some(KeyAction::SelectFeed(5)),
                KeyCode::Char('7') => Some(KeyAction::SelectFeed(6)),
                KeyCode::Char('8') => Some(KeyAction::SelectFeed(7)),
                KeyCode::Char('u') => Some(KeyAction::ToggleHideRead),
                KeyCode::Char('s') => Some(KeyAction::ToggleBookmark),
                KeyCode::Char('B') => Some(KeyAction::ToggleBookmarksView),
                KeyCode::Char('v') => Some(KeyAction::ToggleDensity),
                KeyCode::Char('w') => Some(KeyAction::ToggleSplitPane),
                KeyCode::Char('}') => Some(KeyAction::PreviewScrollDown),
                KeyCode::Char('{') => Some(KeyAction::PreviewScrollUp),
                KeyCode::Char('S') => Some(KeyAction::StartGlobalSearch),
                KeyCode::Char('/') | KeyCode::F(3) => Some(KeyAction::StartSearch),
                KeyCode::Enter => Some(KeyAction::OpenComments),
                KeyCode::Char('a') => Some(KeyAction::OpenArticle),
                _ => None,
            },
            KeyContext::Comments => match code {
                KeyCode::Char('j') | KeyCode::Down => Some(KeyAction::MoveDown),
                KeyCode::Char('k') | KeyCode::Up => Some(KeyAction::MoveUp),
                KeyCode::Char('g') | KeyCode::Home => Some(KeyAction::JumpTop),
                KeyCode::Char('G') | KeyCode::End => Some(KeyAction::JumpBottom),
                KeyCode::Char(']') | KeyCode::PageDown => Some(KeyAction::NextPage),
                KeyCode::Char('[') | KeyCode::PageUp => Some(KeyAction::PrevPage),
                KeyCode::Char('r') | KeyCode::F(5) => Some(KeyAction::Refresh),
                KeyCode::Char('c') => Some(KeyAction::OpenCommentPermalink),
                KeyCode::Char('z') => Some(KeyAction::ToggleCommentCollapse),
                KeyCode::Char('J') => Some(KeyAction::NextRootComment),
                KeyCode::Char('K') => Some(KeyAction::PrevRootComment),
                KeyCode::Char('P') => Some(KeyAction::ParentComment),
                KeyCode::Char('/') | KeyCode::F(3) => Some(KeyAction::StartSearch),
                KeyCode::Char('n') | KeyCode::F(4) => Some(KeyAction::NextMatch),
                KeyCode::Char('H') => Some(KeyAction::NextHighScore),
                KeyCode::Char('L') => Some(KeyAction::OpenLinkPicker),
                _ => None,
            },
        }
    }

    fn plain_action(context: KeyContext, code: KeyCode) -> Option<KeyAction> {
        match context {
            KeyContext::Article => match code {
                KeyCode::Down => Some(KeyAction::MoveDown),
                KeyCode::Up => Some(KeyAction::MoveUp),
                KeyCode::Home => Some(KeyAction::JumpTop),
                KeyCode::End => Some(KeyAction::JumpBottom),
                KeyCode::Char('r') | KeyCode::F(5) => Some(KeyAction::Refresh),
                KeyCode::PageDown | KeyCode::Char(' ') => Some(KeyAction::NextPage),
                KeyCode::PageUp => Some(KeyAction::PrevPage),
                KeyCode::Char('/') | KeyCode::F(3) => Some(KeyAction::StartSearch),
                KeyCode::Char('n') | KeyCode::F(4) => Some(KeyAction::NextMatch),
                KeyCode::Char('i') => Some(KeyAction::ToggleImageLightbox),
                KeyCode::Char('I') => Some(KeyAction::ToggleImages),
                KeyCode::Char('L') => Some(KeyAction::OpenLinkPicker),
                _ => None,
            },
            KeyContext::Search => match code {
                KeyCode::Esc => Some(KeyAction::SearchCancel),
                KeyCode::Enter => Some(KeyAction::SearchApply),
                KeyCode::Backspace => Some(KeyAction::SearchBackspace),
                _ => None,
            },
            KeyContext::List => match code {
                KeyCode::Down => Some(KeyAction::MoveDown),
                KeyCode::Up => Some(KeyAction::MoveUp),
                KeyCode::Home => Some(KeyAction::JumpTop),
                KeyCode::End => Some(KeyAction::JumpBottom),
                KeyCode::Char('r') | KeyCode::F(5) => Some(KeyAction::Refresh),
                KeyCode::PageDown => Some(KeyAction::NextPage),
                KeyCode::PageUp => Some(KeyAction::PrevPage),
                KeyCode::Tab => Some(KeyAction::CycleFeed),
                KeyCode::Char('1') => Some(KeyAction::SelectFeed(0)),
                KeyCode::Char('2') => Some(KeyAction::SelectFeed(1)),
                KeyCode::Char('3') => Some(KeyAction::SelectFeed(2)),
                KeyCode::Char('4') => Some(KeyAction::SelectFeed(3)),
                KeyCode::Char('5') => Some(KeyAction::SelectFeed(4)),
                KeyCode::Char('6') => Some(KeyAction::SelectFeed(5)),
                KeyCode::Char('7') => Some(KeyAction::SelectFeed(6)),
                KeyCode::Char('8') => Some(KeyAction::SelectFeed(7)),
                KeyCode::Char('u') => Some(KeyAction::ToggleHideRead),
                KeyCode::Char('s') => Some(KeyAction::ToggleBookmark),
                KeyCode::Char('B') => Some(KeyAction::ToggleBookmarksView),
                KeyCode::Char('v') => Some(KeyAction::ToggleDensity),
                KeyCode::Char('w') => Some(KeyAction::ToggleSplitPane),
                KeyCode::Char('}') => Some(KeyAction::PreviewScrollDown),
                KeyCode::Char('{') => Some(KeyAction::PreviewScrollUp),
                KeyCode::Char('S') => Some(KeyAction::StartGlobalSearch),
                KeyCode::Char('/') | KeyCode::F(3) => Some(KeyAction::StartSearch),
                KeyCode::Enter => Some(KeyAction::OpenComments),
                KeyCode::Char('a') => Some(KeyAction::OpenArticle),
                _ => None,
            },
            KeyContext::Comments => match code {
                KeyCode::Down => Some(KeyAction::MoveDown),
                KeyCode::Up => Some(KeyAction::MoveUp),
                KeyCode::Home => Some(KeyAction::JumpTop),
                KeyCode::End => Some(KeyAction::JumpBottom),
                KeyCode::PageDown => Some(KeyAction::NextPage),
                KeyCode::PageUp => Some(KeyAction::PrevPage),
                KeyCode::Char('r') | KeyCode::F(5) => Some(KeyAction::Refresh),
                KeyCode::Char('c') => Some(KeyAction::OpenCommentPermalink),
                KeyCode::Char('z') => Some(KeyAction::ToggleCommentCollapse),
                KeyCode::Char('J') => Some(KeyAction::NextRootComment),
                KeyCode::Char('K') => Some(KeyAction::PrevRootComment),
                KeyCode::Char('P') => Some(KeyAction::ParentComment),
                KeyCode::Char('/') | KeyCode::F(3) => Some(KeyAction::StartSearch),
                KeyCode::Char('n') | KeyCode::F(4) => Some(KeyAction::NextMatch),
                KeyCode::Char('H') => Some(KeyAction::NextHighScore),
                KeyCode::Char('L') => Some(KeyAction::OpenLinkPicker),
                _ => None,
            },
        }
    }
}

impl Default for Keymap {
    fn default() -> Self {
        Self::new(KeymapPreset::default())
    }
}

#[cfg(test)]
mod tests {
    use super::{KeyAction, KeyContext, Keymap, KeymapPreset};
    use crossterm::event::KeyCode;

    #[test]
    fn default_preset_is_vim() {
        assert_eq!(Keymap::default().preset(), KeymapPreset::Vim);
    }

    #[test]
    fn vim_keeps_existing_jk_navigation() {
        let map = Keymap::new(KeymapPreset::Vim);
        assert_eq!(
            map.action_for(KeyContext::List, KeyCode::Char('j')),
            Some(KeyAction::MoveDown)
        );
        assert_eq!(
            map.action_for(KeyContext::List, KeyCode::Char('k')),
            Some(KeyAction::MoveUp)
        );
    }

    #[test]
    fn plain_uses_home_end_instead_of_vim_jumps() {
        let map = Keymap::new(KeymapPreset::Plain);
        assert_eq!(
            map.action_for(KeyContext::List, KeyCode::Home),
            Some(KeyAction::JumpTop)
        );
        assert_eq!(map.action_for(KeyContext::List, KeyCode::Char('g')), None);
    }

    #[test]
    fn comments_context_maps_paging_keys() {
        let vim = Keymap::new(KeymapPreset::Vim);
        assert_eq!(
            vim.action_for(KeyContext::Comments, KeyCode::Char(']')),
            Some(KeyAction::NextPage)
        );
        assert_eq!(
            vim.action_for(KeyContext::Comments, KeyCode::Char('[')),
            Some(KeyAction::PrevPage)
        );
        assert_eq!(
            vim.action_for(KeyContext::Comments, KeyCode::PageDown),
            Some(KeyAction::NextPage)
        );
        assert_eq!(
            vim.action_for(KeyContext::Comments, KeyCode::PageUp),
            Some(KeyAction::PrevPage)
        );

        let plain = Keymap::new(KeymapPreset::Plain);
        assert_eq!(
            plain.action_for(KeyContext::Comments, KeyCode::PageDown),
            Some(KeyAction::NextPage)
        );
        assert_eq!(
            plain.action_for(KeyContext::Comments, KeyCode::PageUp),
            Some(KeyAction::PrevPage)
        );
        assert_eq!(
            plain.action_for(KeyContext::Comments, KeyCode::Char(']')),
            None
        );
    }

    #[test]
    fn list_digits_select_numbered_feed_tabs_in_both_presets() {
        for preset in [KeymapPreset::Vim, KeymapPreset::Plain] {
            let map = Keymap::new(preset);
            for (digit, index) in [('1', 0), ('2', 1), ('3', 2), ('4', 3), ('5', 4)] {
                assert_eq!(
                    map.action_for(KeyContext::List, KeyCode::Char(digit)),
                    Some(KeyAction::SelectFeed(index)),
                    "digit {digit} should select feed tab {index} for {preset:?}"
                );
            }
        }
    }

    #[test]
    fn list_read_and_bookmark_keys_are_bound_in_both_presets() {
        for preset in [KeymapPreset::Vim, KeymapPreset::Plain] {
            let map = Keymap::new(preset);
            assert_eq!(
                map.action_for(KeyContext::List, KeyCode::Char('u')),
                Some(KeyAction::ToggleHideRead)
            );
            assert_eq!(
                map.action_for(KeyContext::List, KeyCode::Char('s')),
                Some(KeyAction::ToggleBookmark)
            );
            assert_eq!(
                map.action_for(KeyContext::List, KeyCode::Char('B')),
                Some(KeyAction::ToggleBookmarksView)
            );
        }
    }

    #[test]
    fn feed_tab_digits_do_not_hijack_comments_or_search_input() {
        let map = Keymap::new(KeymapPreset::Vim);
        assert_eq!(
            map.action_for(KeyContext::Comments, KeyCode::Char('1')),
            None
        );
        assert_eq!(map.action_for(KeyContext::Search, KeyCode::Char('1')), None);
    }

    #[test]
    fn list_context_opens_article_view_in_both_presets() {
        for preset in [KeymapPreset::Vim, KeymapPreset::Plain] {
            assert_eq!(
                Keymap::new(preset).action_for(KeyContext::List, KeyCode::Char('a')),
                Some(KeyAction::OpenArticle)
            );
        }
    }

    #[test]
    fn article_context_supports_scroll_search_and_paging() {
        let map = Keymap::new(KeymapPreset::Vim);
        assert_eq!(
            map.action_for(KeyContext::Article, KeyCode::Char('j')),
            Some(KeyAction::MoveDown)
        );
        assert_eq!(
            map.action_for(KeyContext::Article, KeyCode::Char('/')),
            Some(KeyAction::StartSearch)
        );
        assert_eq!(
            map.action_for(KeyContext::Article, KeyCode::Char('n')),
            Some(KeyAction::NextMatch)
        );
        assert_eq!(
            map.action_for(KeyContext::Article, KeyCode::PageDown),
            Some(KeyAction::NextPage)
        );
        assert_eq!(
            map.action_for(KeyContext::Article, KeyCode::Char(' ')),
            Some(KeyAction::NextPage)
        );
        assert_eq!(
            map.action_for(KeyContext::Article, KeyCode::Char('r')),
            Some(KeyAction::Refresh)
        );
    }

    #[test]
    fn search_context_bypasses_global_actions_and_maps_search_controls() {
        for preset in [KeymapPreset::Vim, KeymapPreset::Plain] {
            let map = Keymap::new(preset);
            assert_eq!(
                map.action_for(KeyContext::Search, KeyCode::Esc),
                Some(KeyAction::SearchCancel)
            );
            assert_eq!(
                map.action_for(KeyContext::Search, KeyCode::Backspace),
                Some(KeyAction::SearchBackspace)
            );
            assert_eq!(
                map.action_for(KeyContext::Search, KeyCode::Enter),
                Some(KeyAction::SearchApply)
            );
            assert_eq!(map.action_for(KeyContext::Search, KeyCode::Char('q')), None);
            assert_eq!(map.action_for(KeyContext::Search, KeyCode::Char('o')), None);
            assert_eq!(map.action_for(KeyContext::Search, KeyCode::Char('y')), None);
        }
    }
}
