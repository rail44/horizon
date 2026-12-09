//! A process's standard input and output as streams of bytes of a plugin's
//! store (`horizon:ui/process`): its output as it is read, and what the
//! plugin writes to its input.

use std::pin::Pin;
use std::task::{Context, Poll};

use wasmtime::StoreContextMut;
use wasmtime::component::{
    Destination, Source, StreamConsumer, StreamProducer, StreamResult, VecBuffer,
};

use crate::agent_program::{Input, Output};

/// Gives a process's output, as it comes; none at all when it was read
/// before.
pub(super) struct OutputBytes(pub(super) Option<Output>);

impl<D> StreamProducer<D> for OutputBytes {
    type Item = u8;
    type Buffer = VecBuffer<u8>;

    fn poll_produce<'a>(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        store: StoreContextMut<'a, D>,
        mut destination: Destination<'a, u8, VecBuffer<u8>>,
        finish: bool,
    ) -> Poll<wasmtime::Result<StreamResult>> {
        let Some(output) = &mut self.get_mut().0 else {
            return Poll::Ready(Ok(StreamResult::Dropped));
        };
        let room = destination.remaining(store)?;
        // (A read of nothing asks only whether the stream goes on.)
        if room == Some(0) {
            return Poll::Ready(Ok(StreamResult::Completed));
        }
        match output.poll_recv(cx) {
            Poll::Ready(Some(mut bytes)) => {
                // What has come besides goes in the same read, as far as
                // it has room: each read is a turn of the plugin's.
                let room = room.unwrap_or(usize::MAX);
                while bytes.len() < room
                    && let Ok(more) = output.try_recv()
                {
                    bytes.extend_from_slice(&more);
                }
                destination.set_buffer(VecBuffer::from(bytes));
                Poll::Ready(Ok(StreamResult::Completed))
            }
            Poll::Ready(None) => Poll::Ready(Ok(StreamResult::Dropped)),
            Poll::Pending if finish => Poll::Ready(Ok(StreamResult::Cancelled)),
            Poll::Pending => Poll::Pending,
        }
    }
}

/// Writes what a plugin's stream gives to a process's input; drops what
/// comes once the input is closed.
pub(super) struct InputBytes(pub(super) Option<Input>);

impl<D> StreamConsumer<D> for InputBytes {
    type Item = u8;

    fn poll_consume(
        self: Pin<&mut Self>,
        _: &mut Context<'_>,
        mut store: StoreContextMut<D>,
        mut source: Source<'_, u8>,
        _: bool,
    ) -> Poll<wasmtime::Result<StreamResult>> {
        let mut bytes = Vec::with_capacity(source.remaining(&mut store)?);
        source.read(store, &mut bytes)?;
        if let Some(input) = &self.0
            && !bytes.is_empty()
            && input.send(Some(bytes)).is_err()
        {
            return Poll::Ready(Ok(StreamResult::Dropped));
        }
        Poll::Ready(Ok(StreamResult::Completed))
    }
}
