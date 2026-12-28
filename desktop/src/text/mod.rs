//! 可以換行、選取與複製的文字：對話內容與 Markdown。
//!
//! GPUI Kit 的文字元件把清單與標題的間距寫死，調不成原版的樣子，所以自己排。排版的結果
//! 用 Chrome 實際排出來的位置核對（`tests/chat.json`）。

mod breaks;
pub mod flow;
pub mod markdown;
pub mod page;
pub mod spans;
pub mod view;
