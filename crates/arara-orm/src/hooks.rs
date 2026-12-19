//! Hooks síncronos para validação e transformação de dados. Todo callback
//! de escrita roda antes do commit. Não faça I/O ou publique eventos aqui.
use crate::{Model, Result, Value};

/// Ative com `#[arara(table = "itens", hooks)]` e implemente os métodos desejados.
/// Os callbacks de UPDATE parcial, DELETE e restauração recebem a operação
/// do conjunto de linhas, sem leitura prévia dos registros.
pub trait Hooks: Model {
    fn before_save(&mut self) -> Result<()> {
        Ok(())
    }
    fn before_create(&mut self) -> Result<()> {
        Ok(())
    }
    fn after_create(&self) -> Result<()> {
        Ok(())
    }
    fn after_save(&self) -> Result<()> {
        Ok(())
    }
    fn before_update(_changes: &[(&str, Value)]) -> Result<()> {
        Ok(())
    }
    fn after_update(_affected: u64) -> Result<()> {
        Ok(())
    }
    fn before_delete(_permanent: bool) -> Result<()> {
        Ok(())
    }
    fn after_delete(_permanent: bool, _affected: u64) -> Result<()> {
        Ok(())
    }
    fn before_restore() -> Result<()> {
        Ok(())
    }
    fn after_restore(_affected: u64) -> Result<()> {
        Ok(())
    }
    fn after_find(&mut self) -> Result<()> {
        Ok(())
    }
}

/// Tabela de callbacks gerada pela macro sem exigir Hooks nos modelos existentes.
#[doc(hidden)]
pub struct HookSet<M> {
    pub(crate) before_save: fn(&mut M) -> Result<()>,
    pub(crate) before_create: fn(&mut M) -> Result<()>,
    pub(crate) after_create: fn(&M) -> Result<()>,
    pub(crate) after_save: fn(&M) -> Result<()>,
    pub(crate) before_update: fn(&[(&str, Value)]) -> Result<()>,
    pub(crate) after_update: fn(u64) -> Result<()>,
    pub(crate) before_delete: fn(bool) -> Result<()>,
    pub(crate) after_delete: fn(bool, u64) -> Result<()>,
    pub(crate) before_restore: fn() -> Result<()>,
    pub(crate) after_restore: fn(u64) -> Result<()>,
    pub(crate) after_find: fn(&mut M) -> Result<()>,
}

impl<M: Hooks> HookSet<M> {
    pub const fn for_model() -> Self {
        Self {
            before_save: M::before_save,
            before_create: M::before_create,
            after_create: M::after_create,
            after_save: M::after_save,
            before_update: M::before_update,
            after_update: M::after_update,
            before_delete: M::before_delete,
            after_delete: M::after_delete,
            before_restore: M::before_restore,
            after_restore: M::after_restore,
            after_find: M::after_find,
        }
    }
}
