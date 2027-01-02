//! Unix host qualification using the browser compiler's actual scalar codec.
//! From repository root, compile the dependency subset without its unrelated
//! compiler unit tests, then link the dispatcher and execute the round trip.
//! rustc --edition=2021 --crate-type lib --crate-name codec native/qualification/checkpoint_codec.rs -o /tmp/libcodec.rlib
//! rustc --edition=2021 --test -D warnings native/qualification/checkpoint_codec.rs --extern codec=/tmp/libcodec.rlib -o /tmp/checkpoint_test
//! /tmp/checkpoint_test
#![cfg(unix)]
#[cfg(not(test))]
#[path = "../../src/actor_persistence.rs"]
pub mod actor_persistence;
#[cfg(not(test))]
#[path = "../../src/ast.rs"]
pub mod ast;
/// Stands in for `src/attributes.rs`, which needs the whole compiler. No source
/// with attributes is read here.
#[cfg(not(test))]
mod attributes {
    use crate::{diag::Diagnostic, lexer::Token};
    pub(crate) fn resolve(tokens: Vec<Token>) -> Result<Vec<Token>, Diagnostic> {
        Ok(tokens)
    }
    pub(crate) fn session() {}
}
#[cfg(not(test))]
#[path = "../../src/collection_layout.rs"]
pub mod collection_layout;
#[cfg(not(test))]
#[path = "../../src/collection_layout_plan.rs"]
pub mod collection_layout_plan;
#[cfg(not(test))]
#[path = "../../src/diag_types.rs"]
pub mod diag;
/// Stands in for `src/extension_methods.rs`, which needs the whole compiler.
/// The syntax tree only names this type, and nothing here creates one.
#[cfg(not(test))]
mod extension_methods {
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub(crate) struct Activation;
}
#[cfg(test)]
#[path = "../src/receive_admission_v1.rs"]
pub mod dispatcher;
#[cfg(not(test))]
#[path = "../../src/lexer.rs"]
pub mod lexer;
/// Stands in for `src/project_root_import.rs`, which also needs more of the
/// compiler. No source with imports is read here.
#[cfg(not(test))]
mod project_root_import {
    use crate::{diag::Diagnostic, lexer::Token};
    pub(crate) fn normalize(_: &mut Vec<Token>) -> Result<(), Diagnostic> {
        Ok(())
    }
}
#[cfg(test)]
mod qualification {
    use super::dispatcher;
    use actor_persistence::{ActorStateSchema, StateScalar};
    use ast::*;
    use codec::{actor_persistence, ast, diag};
    use dispatcher::{checkpoint, FrameDispatcher, Mode};
    use std::future::Future;
    use std::sync::{mpsc, Arc};
    use std::task::{Context, Poll, Wake};
    use std::time::Duration;

    struct Signal(mpsc::Sender<()>);
    impl Wake for Signal {
        fn wake(self: Arc<Self>) {
            let _ = self.0.send(());
        }
    }

    #[test]
    fn committed_scalar_checkpoint_round_trip() {
        let pos = diag::Pos { line: 1, col: 1 };
        let actor = ActorDecl {
            name: "Counter".into(),
            pos,
            kind: ActorKind::Default,
            persistence: ActorPersistenceMode::Durable,
            persistence_hooks: vec![],
            receives: None,
            sends: None,
            receive: None,
            methods: vec![],
            fields: vec![Field {
                name: "count".into(),
                pos,
                ty: Type::Int,
                visibility: FieldVisibility::Private,
                mode: FieldMode::ActorState,
                binding: FieldBinding::ActorState,
                referent_mutable: false,
                implicit_binding: false,
                init: None,
            }],
        };
        let schema = ActorStateSchema::for_actor(&actor).unwrap();
        let values = [StateScalar::Int(-42)];
        let dir = std::env::temp_dir().join(format!(
            "atto-roundtrip-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&dir).unwrap();
        let root = dir.clone();
        let (q, worker) = checkpoint::queue(1).unwrap();
        let handle = std::thread::spawn(move || {
            worker.run(|key, bytes| checkpoint::persist_local(&root, key, bytes))
        });
        let d = FrameDispatcher::<(), 1>::new(11, 4, Mode::Concurrent, 1, 0).unwrap();
        let mut request = Box::pin(d.checkpoint(&q, None, || {
            Ok((
                5,
                schema
                    .encode(&values)
                    .map_err(|_| std::io::ErrorKind::InvalidData)?,
            ))
        }));
        let (tx, rx) = mpsc::channel();
        let w = Arc::new(Signal(tx)).into();
        loop {
            match request.as_mut().poll(&mut Context::from_waker(&w)) {
                Poll::Ready(r) => {
                    assert_eq!(r.unwrap().version, 5);
                    break;
                }
                Poll::Pending => rx.recv_timeout(Duration::from_secs(3)).unwrap(),
            }
        }
        drop(request);
        drop(q);
        handle.join().unwrap();
        let mut bytes = std::fs::read(dir.join("11-4-5.snapshot")).unwrap();
        std::fs::remove_dir_all(dir).unwrap();
        assert_eq!(schema.decode(&bytes).unwrap(), values);
        bytes[0] ^= 1;
        assert!(schema.decode(&bytes).is_err());
    }
}
