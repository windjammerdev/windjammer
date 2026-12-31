// WGSL shader metadata
//
// Reads the declarations of a WGSL source at compile time.
// This enables the ShaderGraph system to validate bindings and infer slot numbers.
//
// Extracts:
// - @group(N) @binding(M) declarations
// - var<uniform>, var<storage, read>, var<storage, read_write>
// - Struct type names
// - Entry points (@compute, @vertex, @fragment)
//
// Used by a game engine project's ShaderGraph builder for compile-time validation.

use super::types::{Lexer, Token};

#[derive(Debug, Clone, PartialEq)]
pub struct ShaderMetadata {
    pub bindings: Vec<Binding>,
    pub entry_points: Vec<EntryPoint>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Binding {
    pub group: u32,
    pub binding: u32,
    pub name: String,
    pub binding_type: BindingType,
    pub wgsl_type: String, // "CameraUniforms", "array<vec4<f32>>", etc.
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BindingType {
    Uniform,
    StorageRead,
    StorageReadWrite,
}

#[derive(Debug, Clone, PartialEq)]
pub struct EntryPoint {
    pub name: String,
    pub stage: ShaderStage,
    pub workgroup_size: Option<(u32, u32, u32)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShaderStage {
    Compute,
    Vertex,
    Fragment,
}

/// Read the bindings and entry points a WGSL source declares. The shading language's own lexer (`wjsl`) reads the words, so a
/// variable called `uniform_grid`, a type called `ReadState` and a line comment are a name, a name and nothing.
pub fn extract_shader_metadata(wgsl_source: &str) -> ShaderMetadata {
    let mut out = ShaderMetadata {
        bindings: Vec::new(),
        entry_points: Vec::new(),
    };
    let text = without_block_comments(wgsl_source);
    let mut tokens = Tokens {
        lexer: Lexer::new(&text),
    };
    let mut attributes = Attributes::default();
    while let Some(token) = tokens.next() {
        match token {
            Token::AtGroup => attributes.group = tokens.numbers().first().copied(),
            Token::AtBinding => attributes.binding = tokens.numbers().first().copied(),
            Token::AtCompute => attributes.stage = Some(ShaderStage::Compute),
            Token::AtVertex => attributes.stage = Some(ShaderStage::Vertex),
            Token::AtFragment => attributes.stage = Some(ShaderStage::Fragment),
            Token::AtWorkgroupSize => attributes.workgroup_size = workgroup_size(&tokens.numbers()),
            Token::Var => out
                .bindings
                .extend(binding(&mut tokens, std::mem::take(&mut attributes))),
            Token::Fn => out
                .entry_points
                .extend(entry_point(&mut tokens, std::mem::take(&mut attributes))),
            // the end of a declaration: attributes belong to the declaration they stand before
            Token::Semicolon | Token::LBrace | Token::RBrace => attributes = Attributes::default(),
            _ => {}
        }
    }
    out
}

/// The attributes read so far for the declaration that follows them.
#[derive(Default)]
struct Attributes {
    group: Option<u32>,
    binding: Option<u32>,
    stage: Option<ShaderStage>,
    workgroup_size: Option<(u32, u32, u32)>,
}

/// The tokens of a WGSL source, and the text they were read from.
struct Tokens<'a> {
    lexer: Lexer<'a>,
}

impl<'a> Tokens<'a> {
    fn next(&mut self) -> Option<Token> {
        loop {
            match self.lexer.next_token() {
                // the lexer also answers `Eof` for a character it does not know: only the end of the text ends the source
                Token::Eof if self.lexer.position() < self.lexer.source().len() => {}
                Token::Eof => return None,
                token => return Some(token),
            }
        }
    }

    /// The numbers of an attribute's argument list `( .. )`, up to the first that is not a plain number.
    fn numbers(&mut self) -> Vec<u32> {
        let mut out = Vec::new();
        let mut plain = self.next() == Some(Token::LParen);
        while plain {
            match self.next() {
                Some(Token::IntLiteral(n)) => out.extend(u32::try_from(n)),
                Some(Token::Comma) => {}
                Some(Token::RParen) => return out,
                _ => plain = false,
            }
        }
        Vec::new()
    }

    /// The next word, whatever the lexer takes it for: a variable may be called `read`.
    fn name(&mut self) -> Option<&'a str> {
        self.next()?;
        let read = &self.lexer.source()[..self.lexer.position()];
        let start = read
            .rfind(|c: char| !c.is_alphanumeric() && c != '_')
            .map_or(0, |i| {
                i + read[i..].chars().next().map_or(1, char::len_utf8)
            });
        Some(&read[start..]).filter(|word| !word.is_empty())
    }

    /// The text up to the `;` that ends the declaration.
    fn until_semicolon(&mut self) -> Option<&'a str> {
        let start = self.lexer.position();
        while self.next()? != Token::Semicolon {}
        Some(self.lexer.source()[start..self.lexer.position() - 1].trim())
    }
}

/// `source` with each block comment (WGSL nests them) replaced by a space; the lexer skips line comments itself.
fn without_block_comments(source: &str) -> String {
    let (mut out, mut rest, mut depth) = (String::with_capacity(source.len()), source, 0usize);
    while let Some(c) = rest.chars().next() {
        let taken = if depth == 0 && rest.starts_with("//") {
            rest.find('\n').unwrap_or(rest.len())
        } else if rest.starts_with("/*") {
            depth += 1;
            2
        } else if depth > 0 && rest.starts_with("*/") {
            depth -= 1;
            out.push(' ');
            rest = &rest[2..];
            continue;
        } else {
            c.len_utf8()
        };
        if depth == 0 {
            out.push_str(&rest[..taken]);
        }
        rest = &rest[taken..];
    }
    out
}

/// The binding `var<..> name: Type;` declares; `var` was just read. `None` for a variable that is not a buffer binding.
fn binding(tokens: &mut Tokens<'_>, attributes: Attributes) -> Option<Binding> {
    if tokens.next()? != Token::LAngle {
        return None;
    }
    let space = tokens.next()?;
    let mut access = None;
    loop {
        match tokens.next()? {
            Token::RAngle => break,
            Token::Comma => {}
            token => access = Some(token),
        }
    }
    let binding_type = match (space, access) {
        (Token::Uniform, _) => BindingType::Uniform,
        (Token::Storage, Some(Token::ReadWrite)) => BindingType::StorageReadWrite,
        // WGSL's default for a storage buffer
        (Token::Storage, Some(Token::Read) | None) => BindingType::StorageRead,
        _ => return None,
    };
    let name = tokens.name()?.to_string();
    if tokens.next()? != Token::Colon {
        return None;
    }
    let wgsl_type = tokens.until_semicolon()?.to_string();
    Some(Binding {
        group: attributes.group?,
        binding: attributes.binding?,
        name,
        binding_type,
        wgsl_type,
    })
}

/// The entry point a function with a stage attribute is; `fn` was just read.
fn entry_point(tokens: &mut Tokens<'_>, attributes: Attributes) -> Option<EntryPoint> {
    let stage = attributes.stage?;
    let workgroup_size = attributes
        .workgroup_size
        .filter(|_| stage == ShaderStage::Compute);
    Some(EntryPoint {
        name: tokens.name()?.to_string(),
        stage,
        workgroup_size,
    })
}

/// `@workgroup_size(x, y, z)`: WGSL reads a size that is left out as 1.
fn workgroup_size(sizes: &[u32]) -> Option<(u32, u32, u32)> {
    let (x, rest) = sizes.split_first()?;
    Some((
        *x,
        rest.first().copied().unwrap_or(1),
        rest.get(1).copied().unwrap_or(1),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_single_line_uniform() {
        let source = "@group(0) @binding(0) var<uniform> camera: CameraUniforms;";

        let metadata = extract_shader_metadata(source);
        assert_eq!(metadata.bindings.len(), 1);

        let binding = &metadata.bindings[0];
        assert_eq!(binding.group, 0);
        assert_eq!(binding.binding, 0);
        assert_eq!(binding.name, "camera");
        assert_eq!(binding.binding_type, BindingType::Uniform);
        assert_eq!(binding.wgsl_type, "CameraUniforms");
    }

    #[test]
    fn test_parse_single_line_storage_read() {
        let source = "@group(0) @binding(2) var<storage, read> svo_nodes: array<u32>;";

        let metadata = extract_shader_metadata(source);
        assert_eq!(metadata.bindings.len(), 1, "Expected to parse 1 binding");

        let binding = &metadata.bindings[0];
        assert_eq!(binding.binding, 2);
        assert_eq!(binding.binding_type, BindingType::StorageRead);
        assert_eq!(binding.wgsl_type, "array<u32>");
    }

    #[test]
    fn test_parse_compute_entry_point() {
        let source = r#"
@compute @workgroup_size(8, 8, 1)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
}
        "#;

        let metadata = extract_shader_metadata(source);
        assert_eq!(metadata.entry_points.len(), 1);

        let entry = &metadata.entry_points[0];
        assert_eq!(entry.name, "main");
        assert_eq!(entry.stage, ShaderStage::Compute);
        assert_eq!(entry.workgroup_size, Some((8, 8, 1)));
    }

    fn only_binding(source: &str) -> Binding {
        let metadata = extract_shader_metadata(source);
        assert_eq!(metadata.bindings.len(), 1, "{source}: {metadata:?}");
        metadata.bindings.into_iter().next().unwrap()
    }

    #[test]
    fn the_address_space_is_read_from_the_declaration_not_from_the_names_beside_it() {
        for (space, expected) in [
            ("uniform", BindingType::Uniform),
            ("storage", BindingType::StorageRead),
            ("storage, read", BindingType::StorageRead),
            ("storage, read_write", BindingType::StorageReadWrite),
        ] {
            for name in [
                "cells",
                "uniform_grid",
                "read_write_log",
                "storage_reads",
                "read",
            ] {
                for ty in [
                    "Cells",
                    "array<vec4<f32>>",
                    "UniformState",
                    "read_write_state",
                ] {
                    let found = only_binding(&format!(
                        "@group(1) @binding(2) var<{space}> {name}: {ty}; // uniform"
                    ));
                    let expected = Binding {
                        group: 1,
                        binding: 2,
                        name: name.into(),
                        binding_type: expected.clone(),
                        wgsl_type: ty.into(),
                    };
                    assert_eq!(found, expected, "{space}");
                }
            }
        }
    }

    #[test]
    fn attributes_may_stand_on_lines_of_their_own_and_in_any_order() {
        let source =
            "@binding(3)\n// the camera\n@group(0)\n\nvar<uniform>\n  camera :\n  Camera ;";
        let found = only_binding(source);
        assert_eq!(
            (
                found.group,
                found.binding,
                found.name.as_str(),
                found.wgsl_type.as_str()
            ),
            (0, 3, "camera", "Camera")
        );
    }

    #[test]
    fn a_comment_a_texture_and_a_private_variable_are_no_buffer_binding() {
        let source = "/* @group(0) @binding(0) var<uniform> old: Old; /* nested */ */\n// @group(0) @binding(1) var<uniform> older: Old;\n\
                      var<private> seed: u32;\n@group(0) @binding(2) var sky: texture_2d<f32>;\n@group(0) @binding(4) var<storage> cells: array</* é */Cells>;";
        let found = only_binding(source);
        assert_eq!(
            (found.binding, found.name.as_str(), found.wgsl_type.as_str()),
            (4, "cells", "array< Cells>")
        );
    }

    #[test]
    fn entry_points_are_the_functions_with_a_stage() {
        let source = "fn helper() -> f32 { return 1.0; }\n@workgroup_size(8) @compute fn step(@builtin(global_invocation_id) id: vec3<u32>) { let compute = 1; }\n\
                      @vertex\n\nfn vs() -> @builtin(position) vec4<f32> { return vec4<f32>(); }\n@fragment fn fs() {}\nfn last() {}";
        let found = extract_shader_metadata(source).entry_points;
        let entry = |name: &str, stage, workgroup_size| EntryPoint {
            name: name.into(),
            stage,
            workgroup_size,
        };
        assert_eq!(
            found,
            vec![
                entry("step", ShaderStage::Compute, Some((8, 1, 1))),
                entry("vs", ShaderStage::Vertex, None),
                entry("fs", ShaderStage::Fragment, None)
            ]
        );
    }
}
