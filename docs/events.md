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
the listener. A listener can be private.

Use a field in a pattern such as `#[on("notice.{topic}")]` to listen for
an instance-specific event name. Echo names such as
`echo-private:orders,Notice` use the Livewire client's Echo integration.
Set up Echo and channel authorization separately. Arbitrary runtime
listener lists are not implemented.

Use `@saved="refresh_list"` on a child mount to react in the parent when
the child dispatches `saved`. In JavaScript, the existing
`$wire.$dispatch` and `$wire.$on` APIs are unchanged. Authorize listener
side effects just as you would a normal action.
