# Events

Dispatch a named browser event from one component and receive it in another component, an ancestor view or JavaScript.

Call `cx.dispatch("notice").with(json!({"message": "Ready"}))`.
A positional payload uses a JSON array. For component targeting, end the
call with `.to::<NoticeReceiver>()`. Use `.to_self()` to target the
sender, `.to_ref("sink")` for a wire ref, or `.to_el("#sink")` for a
selector.

Place `#[on("notice")]` on a method in a `#[oxwire::actions]` block.
A named payload field `message` maps to a Rust argument of that name.
The demo targets its notice receiver and changes the rendered text in
the listener. In Livewire 4.4.11, a public listener method is also callable by
method name. Oxwire now matches that behavior for `pub` methods, even if the
current event subscription does not match. Authorize the operation inside
the listener or use `#[authorize(...)]` to protect both entry points.
Remove `pub` from existing
`#[on]` methods that should remain event-only. A private attributed method
is an Oxwire extension and still checks the current event name.

```rust
use oxwire::prelude::*;

#[oxwire::component(template = r#"<button wire:click="send">Send</button>"#)]
#[derive(Default, Serialize, Deserialize)]
pub struct NoticeSender {}

#[oxwire::actions]
impl NoticeSender {
    pub fn send(&mut self, #[cx] cx: &mut Cx) {
        cx.dispatch("notice")
            .with(json!({ "message": "Ready" }))
            .to::<NoticeReceiver>();
    }
}

#[oxwire::component(template = "<div>{{ text }}</div>")]
#[derive(Default, Serialize, Deserialize)]
pub struct NoticeReceiver {
    #[locked]
    pub text: String,
}

#[oxwire::actions]
impl NoticeReceiver {
    #[on("notice")]
    fn receive(&mut self, message: String) {
        self.text = message;
    }
}
```

Use a pattern such as `#[on("notice.{topic}.{channel}")]` to listen for
an instance-specific event name with one or more placeholders. A missing
or null component property fails resolution. Echo names such as
`echo-private:orders,Notice` use the Livewire client's Echo integration.
Set up Echo and channel authorization separately.

For a runtime listener list, define `get_listeners(&self)` inside the
actions block. It returns `Vec<(String, &'static str)>` of event and public
action names. For example, return
`vec![(format!("notice.{}", self.topic), "receive")]`. An attribute for
the same pattern takes precedence. The server checks its current listener
list before dispatching an event to a listener. The browser only registers listeners on
initial mount or after a lazy component has mounted.

Use `@saved="refresh_list"` on a child mount to react in the parent when
the child dispatches `saved`. In JavaScript, the existing
`$wire.$dispatch` and `$wire.$on` APIs are unchanged. Authorize listener
side effects just as you would a normal action.
