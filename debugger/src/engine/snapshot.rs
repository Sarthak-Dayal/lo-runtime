//! Object graph snapshots using the native reflection ABI in runtime-abi.md §5.1.
//! The existing DWARF member layouts cover classes without reflection records.

use std::collections::{hash_map::Entry, BTreeMap, BTreeSet, HashMap};

use super::{eval::Place, Engine};
use crate::error::{Error, Result};
use crate::model::{Addr, Program, Type};
use crate::process::{Launcher, Memory};
use crate::script::SourceExpr;
use crate::transcript::{Event, PathChange};
use crate::value::{dynamic_class_name, members_in_order, read_text, render_string};

const REFLECTION_TABLE: &str = "lo_reflect_classes";
const TABLE_ENTRIES_OFFSET: u64 = 8;
const CLASS_ENTRY_SIZE: usize = 16;
const FIELD_RECORD_SIZE: usize = 24;
const DESCRIPTOR_SIZE_OFFSET: u64 = 24;
const OBJECT_HEADER_SIZE: u64 = 16;
const MAX_CLASSES: usize = 16_384;
const MAX_PATHS: usize = 8_192;
const MAX_PATH_LENGTH: usize = 4_096;

pub(super) struct SavedSnapshot {
    expr: SourceExpr,
    graph: Graph,
}

struct Graph {
    objects: usize,
    paths: BTreeMap<String, String>,
}

struct Class {
    name: String,
    fields: Vec<Field>,
}

struct Field {
    name: String,
    offset: u64,
    kind: Kind,
}

#[derive(Clone, Copy)]
enum Kind {
    Int,
    Bool,
    String,
    Reference,
}

fn address(base: Addr, offset: u64) -> Result<Addr> {
    base.checked_add(offset)
        .ok_or_else(|| Error::Eval("snapshot address overflow".into()))
}

fn word(record: &[u8], index: usize) -> u64 {
    u64::from_le_bytes(record[index..index + 8].try_into().unwrap())
}

fn dword(record: &[u8], index: usize) -> u32 {
    u32::from_le_bytes(record[index..index + 4].try_into().unwrap())
}

fn read_classes(mem: &mut dyn Memory, table: Addr) -> Result<HashMap<Addr, Addr>> {
    let count = mem.read_u32(table)? as usize;
    if count > MAX_CLASSES {
        return Err(Error::Eval(
            "reflection class table exceeds snapshot limits".into(),
        ));
    }
    let mut data = vec![0; count * CLASS_ENTRY_SIZE];
    mem.read(address(table, TABLE_ENTRIES_OFFSET)?, &mut data)?;
    Ok(data
        .chunks_exact(CLASS_ENTRY_SIZE)
        .map(|entry| (word(entry, 0), word(entry, 8)))
        .collect())
}

fn read_name(mem: &mut dyn Memory, ptr: Addr, len: u32) -> Result<String> {
    if len as usize > MAX_PATH_LENGTH {
        return Err(Error::Eval(
            "reflection name exceeds snapshot limits".into(),
        ));
    }
    read_text(mem, ptr, len)
}

fn read_reflected_class(
    mem: &mut dyn Memory,
    descriptor: Addr,
    metadata: Addr,
) -> Result<Option<Class>> {
    let size = u64::from(mem.read_u32(address(descriptor, DESCRIPTOR_SIZE_OFFSET)?)?);

    let mut header = [0; 24];
    mem.read(metadata, &mut header)?;
    if word(&header, 0) != descriptor {
        return Err(Error::Eval(
            "snapshot reflection descriptor mismatch".into(),
        ));
    }
    let count = dword(&header, 8) as usize;
    if count == 0 && word(&header, 16) == 0 && size > OBJECT_HEADER_SIZE {
        // The emitter can omit field records when the executable uses only
        // method or constructor reflection.
        return Ok(None);
    }
    let name_ptr = mem.read_u64(descriptor)?;
    let name_len = mem.read_u32(address(descriptor, 8)?)?;
    let name = read_name(mem, name_ptr, name_len)?;
    if count > MAX_PATHS || (count > 0 && word(&header, 16) == 0) {
        return Err(Error::Eval(format!("invalid field metadata for {name}")));
    }
    let mut data = vec![0; count * FIELD_RECORD_SIZE];
    if !data.is_empty() {
        mem.read(word(&header, 16), &mut data)?;
    }
    let mut fields = Vec::with_capacity(count);
    for record in data.chunks_exact(FIELD_RECORD_SIZE) {
        let offset = u64::from(dword(record, 12));
        let kind = match word(record, 16) {
            2 => Kind::Int,
            3 => Kind::Bool,
            4 => Kind::String,
            8.. => Kind::Reference,
            _ => {
                return Err(Error::Eval(format!(
                    "invalid reflection field tag in {name}"
                )))
            }
        };
        // Native LO reserves one word for every field, including primitives.
        if offset < OBJECT_HEADER_SIZE || offset + 8 > size {
            return Err(Error::Eval(format!(
                "invalid reflection field offset in {name}"
            )));
        }
        fields.push(Field {
            name: read_name(mem, word(record, 0), dword(record, 8))?,
            offset,
            kind,
        });
    }
    Ok(Some(Class { name, fields }))
}

fn read_dwarf_class(mem: &mut dyn Memory, program: &Program, object: Addr) -> Result<Class> {
    let name = dynamic_class_name(mem, object)?;
    let fields = members_in_order(program, &name)?
        .map(|member| {
            let kind = match program.types.get(member.type_id) {
                Some(Type::Int) => Kind::Int,
                Some(Type::Bool) => Kind::Bool,
                Some(Type::Pointer { pointee }) => match program.types.get(*pointee) {
                    Some(Type::Class(class)) if class.name == "String" => Kind::String,
                    Some(Type::Class(_)) => Kind::Reference,
                    _ => return Err(Error::Eval(format!("invalid reference type in {name}"))),
                },
                _ => return Err(Error::Eval(format!("invalid DWARF field type in {name}"))),
            };
            Ok(Field {
                name: member.name.clone(),
                offset: member.offset,
                kind,
            })
        })
        .collect::<Result<_>>()?;
    Ok(Class { name, fields })
}

fn capture(
    mem: &mut dyn Memory,
    program: &Program,
    table: Option<Addr>,
    root_slot: Addr,
    name: &str,
) -> Result<Graph> {
    let class_index = match table {
        Some(table) => read_classes(mem, table)?,
        None => HashMap::new(),
    };
    let mut classes = HashMap::new();
    let mut visited = HashMap::new();
    let mut paths = BTreeMap::new();
    let mut pending = vec![(name.to_owned(), root_slot, Kind::Reference)];
    while let Some((path, slot, kind)) = pending.pop() {
        let value = match kind {
            Kind::Int => mem.read_i32(slot)?.to_string(),
            Kind::Bool => (mem.read_u8(slot)? != 0).to_string(),
            Kind::String => match mem.read_u64(slot)? {
                0 => "null".into(),
                obj => render_string(mem, obj)?,
            },
            Kind::Reference => {
                let object = mem.read_u64(slot)?;
                if object == 0 {
                    "null".into()
                } else if let Some(first_path) = visited.get(&object) {
                    format!("alias {first_path}")
                } else {
                    let descriptor = mem.read_u64(object)?;
                    let class = match classes.entry(descriptor) {
                        Entry::Occupied(entry) => entry.into_mut(),
                        Entry::Vacant(entry) => {
                            let reflected = match class_index.get(&descriptor) {
                                Some(&metadata) => read_reflected_class(mem, descriptor, metadata)?,
                                None => None,
                            };
                            let class = match reflected {
                                Some(class) => class,
                                None => read_dwarf_class(mem, program, object)?,
                            };
                            entry.insert(class)
                        }
                    };
                    if paths.len() + pending.len() + class.fields.len() >= MAX_PATHS {
                        return Err(Error::Eval(
                            "object graph exceeds snapshot path limit".into(),
                        ));
                    }
                    visited.insert(object, path.clone());
                    for field in class.fields.iter().rev() {
                        let member_path = format!("{path}.{}", field.name);
                        if member_path.len() > MAX_PATH_LENGTH {
                            return Err(Error::Eval(
                                "object graph exceeds snapshot depth limit".into(),
                            ));
                        }
                        pending.push((member_path, address(object, field.offset)?, field.kind));
                    }
                    format!("object {}", class.name)
                }
            }
        };
        paths.insert(path, value);
    }
    Ok(Graph {
        objects: visited.len(),
        paths,
    })
}

impl<L: Launcher> Engine<L> {
    fn capture_graph(&mut self, expr: &SourceExpr) -> Result<Graph> {
        let Place::Typed { addr, ty } = self.evaluate(&expr.expr)? else {
            return Err(Error::Eval(
                "snapshot requires a Live Oak object reference".into(),
            ));
        };
        let program = &self.debug.program;
        let object_type = match program.types.get(ty) {
            Some(Type::Pointer { pointee }) => program.types.get(*pointee),
            _ => None,
        };
        if !matches!(object_type, Some(Type::Class(c)) if c.name != "String") {
            return Err(Error::Eval(
                "snapshot requires a Live Oak object reference".into(),
            ));
        }
        let table = self
            .symbols
            .iter()
            .find(|symbol| symbol.name == REFLECTION_TABLE && symbol.value != 0)
            .map(|symbol| symbol.value);
        capture(
            super::running(&mut self.proc)?,
            program,
            table,
            addr,
            &expr.text,
        )
    }

    pub(super) fn capture_snapshot(&mut self, expr: &SourceExpr) -> Result<Vec<Event>> {
        let graph = self.capture_graph(expr)?;
        let event = Event::Snapshot {
            expr: expr.text.clone(),
            objects: graph.objects,
            paths: graph.paths.len(),
        };
        self.snapshot = Some(SavedSnapshot {
            expr: expr.clone(),
            graph,
        });
        Ok(vec![event])
    }

    pub(super) fn diff_snapshot(&mut self) -> Result<Vec<Event>> {
        let expr = self
            .snapshot
            .as_ref()
            .ok_or_else(|| Error::Eval("capture a snapshot first".into()))?
            .expr
            .clone();
        let current = self.capture_graph(&expr)?;
        let original = &self.snapshot.as_ref().unwrap().graph.paths;
        let paths: BTreeSet<_> = original.keys().chain(current.paths.keys()).collect();
        let changes = paths
            .into_iter()
            .filter_map(|path| {
                let before = original.get(path);
                let after = current.paths.get(path);
                (before != after).then(|| PathChange {
                    path: path.clone(),
                    before: before.cloned(),
                    after: after.cloned(),
                })
            })
            .collect();
        Ok(vec![Event::Diff {
            expr: expr.text,
            changes,
        }])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{ClassType, Member};
    use crate::process::mock::MockProcess;

    fn words(values: &[u64]) -> Vec<u8> {
        values
            .iter()
            .flat_map(|value| value.to_le_bytes())
            .collect()
    }

    #[test]
    fn reflection_and_dwarf_capture_the_same_self_cycle() {
        let mut mem = MockProcess::new();
        let table = 0x1000;
        let descriptor = 0x2000;
        let metadata = 0x3000;
        let fields = 0x4000;
        let root = 0x6000;
        let object = 0x7000;
        mem.map(table, words(&[1, descriptor, metadata]));
        mem.map(descriptor, words(&[0x5000, 4, 0, 32]));
        mem.map(metadata, words(&[descriptor, 2, fields]));
        mem.map(
            fields,
            words(&[
                0x5010,
                (16 << 32) | 4,
                descriptor,
                0x5020,
                (24 << 32) | 5,
                2,
            ]),
        );
        mem.map(0x5000, b"Node".to_vec());
        mem.map(0x5010, b"next".to_vec());
        mem.map(0x5020, b"count".to_vec());
        mem.map(root, words(&[object]));
        mem.map(object, words(&[descriptor, 0, object, 7]));

        let program = Program {
            types: vec![
                Type::Class(ClassType {
                    name: "Node".into(),
                    byte_size: 32,
                    parent: None,
                    members: vec![
                        Member {
                            name: "next".into(),
                            type_id: 1,
                            offset: 16,
                        },
                        Member {
                            name: "count".into(),
                            type_id: 2,
                            offset: 24,
                        },
                    ],
                }),
                Type::Pointer { pointee: 0 },
                Type::Int,
            ],
            ..Program::default()
        };
        let without_types = Program::default();
        let reflected = capture(&mut mem, &without_types, Some(table), root, "box").unwrap();
        let dwarf = capture(&mut mem, &program, None, root, "box").unwrap();
        assert_eq!(reflected.objects, 1);
        assert_eq!(reflected.paths["box.next"], "alias box");
        assert_eq!(reflected.paths["box.count"], "7");
        assert_eq!(reflected.paths, dwarf.paths);
        assert!(capture(&mut mem, &without_types, None, root, "box").is_err());
    }
}
