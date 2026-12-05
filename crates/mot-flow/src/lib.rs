//! mot flow model and headless runtime.
//!
//! A [`Flow`] is a graph of nodes (MIDI in/out, OSC receive/send, Lua
//! processors, bridges, monitors and manual senders) saved as JSON. The
//! [`runtime`] runs a flow without any user interface; `mot run` and
//! `mot-gui` both use it.

pub mod events;
pub mod model;
pub mod presets;
pub mod runtime;
pub mod validate;

pub use model::{Edge, Endpoint, Flow, MidiPort, Node, NodeKind, PortType};
pub use runtime::{start, start_with_flag, FlowEvent, FlowHandle, Message};
pub use validate::{validate, FlowError};

pub use events::{event_channel, FlowEventReceiver, FlowEventSender};
