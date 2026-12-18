use tree_sitter::Node;

use super::{Engine, NodeKind, is_string_kind};

pub(super) fn node_kind(engine: Engine, node: Node) -> NodeKind {
    let kind = node.kind();
    if kind.contains("comment") {
        return NodeKind::Comment;
    }
    let parent = node.parent().map(|parent| parent.kind()).unwrap_or("");
    match engine {
        Engine::Html => match kind {
            "tag_name" => NodeKind::TagName,
            "attribute" | "attribute_name" => NodeKind::Attribute,
            "attribute_value" | "quoted_attribute_value" => NodeKind::AttributeValue,
            "start_tag" | "self_closing_tag" => NodeKind::OpenTag,
            "end_tag" => NodeKind::CloseTag,
            _ => NodeKind::Other,
        },
        Engine::Xml => match kind {
            "Name" if matches!(parent, "STag" | "ETag" | "EmptyElemTag") => NodeKind::TagName,
            "Attribute" => NodeKind::Attribute,
            "AttValue" => NodeKind::AttributeValue,
            "STag" | "EmptyElemTag" => NodeKind::OpenTag,
            "ETag" => NodeKind::CloseTag,
            _ => NodeKind::Other,
        },
        Engine::Css => match kind {
            "declaration" => NodeKind::CssDeclaration,
            "property_name" => NodeKind::CssPropertyName,
            "selectors" => NodeKind::CssSelector,
            "block" => NodeKind::Block,
            _ if is_string_kind(kind) => NodeKind::String,
            _ if parent == "declaration" && node.is_named() => NodeKind::CssValue,
            _ => NodeKind::Other,
        },
        Engine::JavaScript | Engine::TypeScript | Engine::Tsx => match kind {
            "jsx_opening_element" | "jsx_self_closing_element" => NodeKind::OpenTag,
            "jsx_closing_element" => NodeKind::CloseTag,
            "jsx_element" => NodeKind::JsxElement,
            "jsx_attribute" => NodeKind::Attribute,
            "jsx_expression" => NodeKind::Escape,
            "call_expression" | "new_expression" => NodeKind::Call,
            "member_expression" | "subscript_expression" => NodeKind::Member,
            "arguments" | "formal_parameters" => NodeKind::Arguments,
            "array" | "object" => NodeKind::Literal,
            "identifier" | "object_pattern" | "array_pattern"
                if parent == "variable_declarator" =>
            {
                NodeKind::Definition
            }
            "import_statement"
            | "pair"
            | "public_field_definition"
            | "field_definition"
            | "type_annotation"
            | "assignment_expression"
            | "augmented_assignment_expression"
            | "shorthand_property_identifier" => NodeKind::Definition,
            "statement_block" | "class_body" => NodeKind::Block,
            _ if is_string_kind(kind) => NodeKind::String,
            _ => NodeKind::Other,
        },
        Engine::Python => match kind {
            "call" => NodeKind::Call,
            "attribute" => NodeKind::Member,
            "argument_list" | "parameters" => NodeKind::Arguments,
            "list" | "dictionary" | "set" | "tuple" => NodeKind::Literal,
            "assignment" | "import_statement" | "import_from_statement" => NodeKind::Definition,
            "block" => NodeKind::Block,
            _ if is_string_kind(kind) => NodeKind::String,
            _ => NodeKind::Other,
        },
        _ => match kind {
            "call_expression" | "method_invocation" | "function_call_expression" => NodeKind::Call,
            _ if is_string_kind(kind) => NodeKind::String,
            _ if kind.ends_with("block") || kind == "compound_statement" => NodeKind::Block,
            _ => NodeKind::Other,
        },
    }
}
