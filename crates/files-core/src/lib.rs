//! openAE's file model with no UI dependency, so all of it can be tested
//! headless: reading files as text, open documents, the file tree model
//! (an arena of nodes with stable ids and `.gitignore` rules), and watcher
//! debouncing.

pub mod debounce;
pub mod documents;
pub mod file_content;
pub mod file_tree;
