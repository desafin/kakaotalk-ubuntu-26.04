//! 설치 과정을 알리는 곳. 터미널에는 항상 적고, 진행 창이 있으면 거기에도 보여 준다.

use crate::Result;
use crate::gui::ProgressDialog;

/// 진행 창에서 취소했을 때 설치 단계들이 돌려주는 오류.
pub const CANCELLED: &str = "설치를 취소했습니다.";

pub struct Reporter {
    dialog: Option<ProgressDialog>,
    warnings: Vec<String>,
    /// 터미널에 줄바꿈 없이 진행률을 적는 중인지
    line_open: bool,
}

impl Reporter {
    pub fn terminal() -> Reporter {
        Reporter { dialog: None, warnings: Vec::new(), line_open: false }
    }

    pub fn with_dialog(dialog: ProgressDialog) -> Reporter {
        Reporter { dialog: Some(dialog), warnings: Vec::new(), line_open: false }
    }

    /// 진행 창에서 취소했으면(창을 닫은 것도 포함) 오류를 돌려준다.
    pub fn check(&mut self) -> Result<()> {
        if self.dialog.as_mut().is_some_and(|dialog| dialog.closed()) {
            return Err(CANCELLED.to_string());
        }
        Ok(())
    }

    fn end_line(&mut self) {
        if self.line_open {
            self.line_open = false;
            eprintln!();
        }
    }

    /// 지금 시작하는 단계.
    pub fn step(&mut self, text: &str) -> Result<()> {
        self.end_line();
        eprintln!("{text}");
        if let Some(dialog) = &mut self.dialog {
            dialog.busy(text);
        }
        self.check()
    }

    /// 내려받기 진행률. `total`은 전체 크기를 알 때만 있다.
    pub fn download(&mut self, what: &str, done: u64, total: Option<u64>) -> Result<()> {
        let percent = total.filter(|total| *total > 0).map(|total| done * 100 / total);
        let text = match (percent, total) {
            (Some(percent), Some(total)) => {
                format!("{what} 내려받는 중... {percent}% ({}/{} MB)", done >> 20, total >> 20)
            }
            _ => format!("{what} 내려받는 중... {} MB", done >> 20),
        };
        eprint!("\r{text}   ");
        self.line_open = true;
        if let Some(dialog) = &mut self.dialog {
            match percent {
                Some(percent) => dialog.percent(percent, &text),
                None => dialog.busy(&text),
            }
        }
        self.check()
    }

    /// 터미널에서만 의미 있는 세부 정보.
    pub fn info(&mut self, text: &str) {
        self.end_line();
        println!("{text}");
    }

    /// 설치는 계속하지만 사용자가 알아야 하는 문제.
    pub fn warn(&mut self, text: &str) {
        self.end_line();
        eprintln!("경고: {text}");
        self.warnings.push(text.to_string());
    }

    /// 진행 창을 닫고 그동안 모인 경고를 돌려준다.
    pub fn finish(mut self) -> Vec<String> {
        self.end_line();
        std::mem::take(&mut self.warnings)
    }
}
