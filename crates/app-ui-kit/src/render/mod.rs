pub mod blocks;
pub mod elements;
mod flow_text;
pub mod hooks;
pub(crate) mod link_click;
mod link_drag;
pub mod link_menu;
mod link_tooltip;
mod selectable;
pub(crate) mod syntax;

pub use blocks::{
    Block, TableCell, layout_blocks, layout_card_blocks, strip_image_placeholders, table_images,
};
pub use elements::{
    CODE_BLOCK_TAG, CODE_BODY_TAG, CODE_LINE_TAG, CODE_LINES_TAG, CODE_ROW_HEIGHT,
    FORWARD_HEADER_TAG, FORWARD_QUOTE_TAG, FORWARD_SENDER_TAG, FORWARD_TIME_TAG, highlight_styles,
    render_blocks, render_code_row, render_table, table_preferred_width,
};
pub use link_drag::link_drag_area;
