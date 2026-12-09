//! Bounded inventory derivation shared by the compiler test bridge and standalone reference.
//! Not a production copy-admission decision. No inheritance or cyclic layouts.
use std::collections::{BTreeMap,BTreeSet};
use super::canonical::{FieldKind,TypeDescriptor,TypeId};
type Path=Vec<u32>;
const MAX_CELLS:usize=64;
const MAX_DEPTH:usize=4;
#[derive(Debug,PartialEq,Eq)]
pub(super) enum InventoryError { Budget, Layout }
pub(super) fn descriptor_inventory(descriptors: &[TypeDescriptor], root: TypeId) -> Result<BTreeMap<Path, (TypeId, FieldKind)>, InventoryError> {
    if descriptors.is_empty() || descriptors.len() > MAX_CELLS { return Err(InventoryError::Budget); }
    let mut all = BTreeMap::new();
    let mut fields = 0usize;
    for d in descriptors {
        if d.id == 0 || d.parent.is_some() || all.insert(d.id, d).is_some() {
            return Err(InventoryError::Layout);
        }
        fields = fields.checked_add(d.fields.len()).ok_or(InventoryError::Budget)?;
        if fields > MAX_CELLS { return Err(InventoryError::Budget); }
        let mut ids = BTreeSet::new();
        for f in &d.fields {
            if f.id == 0 || !ids.insert(f.id) { return Err(InventoryError::Layout); }
        }
    }
    fn walk(id: TypeId, all: &BTreeMap<TypeId, &TypeDescriptor>, path: &mut Path,
            pending: &mut BTreeSet<TypeId>, result: &mut BTreeMap<Path, (TypeId, FieldKind)>,
            work: &mut usize) -> Result<(), InventoryError> {
        if !pending.insert(id) { return Err(InventoryError::Layout); }
        let ty = all.get(&id).ok_or(InventoryError::Layout)?;
        if !ty.shallow_copy_witness { return Err(InventoryError::Layout); }
        for f in &ty.fields {
            *work = work.checked_add(1).ok_or(InventoryError::Budget)?;
            if *work > MAX_CELLS { return Err(InventoryError::Budget); }
            match f.kind {
                FieldKind::Scalar | FieldKind::ImmutableShared => {}
                FieldKind::OwnedMutable(child) | FieldKind::SharedMutable(child) => {
                    if path.len() >= MAX_DEPTH || result.len() >= MAX_CELLS {
                        return Err(InventoryError::Budget);
                    }
                    path.push(f.id);
                    if result.insert(path.clone(), (child, f.kind)).is_some() { return Err(InventoryError::Layout); }
                    walk(child, all, path, pending, result, work)?;
                    path.pop();
                }
                FieldKind::Borrowed | FieldKind::Resource | FieldKind::Unresolved => {
                    return Err(InventoryError::Layout);
                }
            }
        }
        pending.remove(&id);
        Ok(())
    }
    let mut result = BTreeMap::new();
    walk(root, &all, &mut Vec::new(), &mut BTreeSet::new(), &mut result, &mut 0)?;
    Ok(result)
}
