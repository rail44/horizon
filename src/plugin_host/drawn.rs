//! An element of a plugin's that a program draws (`horizon:ui/drawing`,
//! `crate::drawing`), as the plugin holds it.

use std::pin::Pin;
use std::task::{Context, Poll};

use horizon_drawing::ToProgram;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use wasmtime::StoreContextMut;
use wasmtime::component::{Destination, StreamProducer, StreamResult};

use super::*;
use crate::agent_program::{AgentProcess, Output};
use crate::drawing::{Drawn, ToInput};

/// A drawing, held by the plugin.
pub struct DrawingHeld {
    id: u64,
    input: ToInput,
    /// The program's words for the plugin, until they are read.
    told: Option<UnboundedReceiver<String>>,
}

/// What an element is drawn with, left for the page.
pub(super) struct ToDraw {
    node: NodeId,
    input: ToInput,
    output: Output,
    told: UnboundedSender<String>,
}

impl ToDraw {
    pub(super) fn draw(self, wake: Wake) -> Drawn {
        crate::drawing::draw(El(self.node), self.input, self.output, self.told, wake)
    }
}

impl super::horizon::ui::drawing::Host for State {}

impl super::horizon::ui::drawing::HostDrawing for State {
    fn new(
        &mut self,
        node: u64,
        process: Resource<AgentProcess>,
    ) -> wasmtime::Result<Resource<DrawingHeld>> {
        self.viewed()?;
        let node = self.own(node)?;
        let process = self.table.get(&process)?;
        let none = |what: &str| wasmtime::Error::msg(format!("the process's {what}"));
        let input = process.input().ok_or_else(|| none("input is closed"))?;
        let output = process.output().ok_or_else(|| none("output was read"))?;
        let (told, heard) = unbounded_channel();
        self.drawings += 1;
        let id = self.drawings;
        let held = DrawingHeld {
            id,
            input: input.downgrade(),
            told: Some(heard),
        };
        let to_draw = ToDraw {
            node,
            input: held.input.clone(),
            output,
            told,
        };
        if let Some(before) = self.drawn.insert(node, id) {
            self.ask(Asked::EndDrawing(before));
        }
        self.ask(Asked::Draw(id, to_draw));
        Ok(self.table.push(held)?)
    }

    fn tell(&mut self, drawing: Resource<DrawingHeld>, words: String) -> wasmtime::Result<()> {
        let held = self.table.get(&drawing)?;
        crate::drawing::tell(&held.input, &ToProgram::Told(words));
        Ok(())
    }

    fn drop(&mut self, drawing: Resource<DrawingHeld>) -> wasmtime::Result<()> {
        let held = self.table.delete(drawing)?;
        self.drawn.retain(|_, id| *id != held.id);
        self.ask(Asked::EndDrawing(held.id));
        Ok(())
    }
}

impl<T: Send> super::horizon::ui::drawing::HostDrawingWithStore<T> for HasSelf<State> {
    fn told(
        mut host: wasmtime::component::Access<'_, T, Self>,
        drawing: Resource<DrawingHeld>,
    ) -> wasmtime::Result<StreamReader<String>> {
        let told = host.get().table.get_mut(&drawing)?.told.take();
        StreamReader::new(host, Words { told, next: None })
    }
}

/// Gives a program's words as they come; none at all when they were read
/// before.
struct Words {
    told: Option<UnboundedReceiver<String>>,
    next: Option<String>,
}

impl<D> StreamProducer<D> for Words {
    type Item = String;
    type Buffer = Option<String>;

    fn poll_produce<'a>(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        store: StoreContextMut<'a, D>,
        destination: Destination<'a, String, Option<String>>,
        finish: bool,
    ) -> Poll<wasmtime::Result<StreamResult>> {
        let this = self.get_mut();
        let told = &mut this.told;
        let receive = || match told {
            Some(told) => told.poll_recv(cx),
            None => Poll::Ready(None),
        };
        crate::streams::hand_over(&mut this.next, receive, store, destination, finish)
    }
}
