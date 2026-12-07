# Validation and forms

Declare field rules on a component or form, then validate the submitted values before using them in an action.

Use `#[oxwire::form]` on a named struct with `Default`, `Serialize` and
`Deserialize`. The form macro supplies the wire codec. Derive
`oxwire::Rules` for validation. A non-optional form starts with its Rust
default and hydrates from the component snapshot.

```rust
use oxwire::prelude::*;

#[oxwire::form]
#[derive(Default, Serialize, Deserialize, oxwire::Rules)]
struct TaskForm {
    #[validate(message(required, "Enter a task."), max_length(120))]
    title: String,
}

#[oxwire::component]
#[derive(Default, Serialize, Deserialize)]
struct Tasks {
    form: TaskForm,
}

#[oxwire::actions]
impl Tasks {
    pub async fn add(&mut self, #[cx] cx: &mut Cx) -> Result<()> {
        let data = cx.validate_component(self).await?;
        // Use data["title"] to save the validated title.
        let _ = data;
        Ok(())
    }
}
```

`validate_component` combines all declared forms and the component's own rules.
The result is a map of validated values. Form data is merged in order, then
the component's data, so a root field wins when names overlap. Errors from a
form keep their component prefix. Use
`cx.validate(&self.form).prefix("form")` to validate only the form, or
`cx.validate_component_only("form.title", self)` for a single field.

```blade
<form wire:submit="add">
    <label>New task <input wire:model.live="form.title"></label>
    <button>Add</button>
    <!--[if BLOCK]><![endif]-->
    @error('form.title')
        <p>{{ message }}</p>
    @enderror
    <!--[if ENDBLOCK]><![endif]-->
</form>
```

`#[validate(...)]` revalidates the changed field on update by default. Use
`manual` on that attribute to validate only when called. The older
`#[rules(..., live)]` spelling still works. A bare `#[validate]` marks a
field that gets its rules at runtime. Use
`#[validate(path("items.*.name"), required)]` for entries in a collection.

Implement `ValidationHooks` on a type deriving `Rules` to provide runtime
`rules`, `messages`, `validation_attributes` or `prepare_for_validation`.
Rules are typed Laravel for Rust `Rule` values. Key messages by
`field.rule` and display names by field. Use `validate_with` or
`validate_only_with` on a type implementing `Rules` to supply explicit
rules. These methods still prepare the input and use the type's messages and
labels unless you provide the corresponding map. `data_overrides` overlays
temporary inputs before preparation without changing component state.

`with_validator` attaches a one-shot callback to the next root validator.
A delegated form check, including live validation, does not consume it.
`prefix` only changes message keys. It neither changes validator ownership
nor prevents the callback from running. A setup error such as a rule for a
missing property leaves the callback available for the next check.

A concrete wildcard check narrows that collection to the requested key and
keeps other input available for cross-field rules. To save validated rows,
declare rules for each key you want back. A plain array or list rule uses
only its concrete descendant rules to choose keys. If none expand, as with
an empty list, the whole value is kept. To accept an object with only named
keys and keep it whole, use `("allowed_keys", Rule::allowed_keys(["a", "b"]))`
for Laravel's `array:a,b` behavior.

Like Laravel, Oxwire expands dependent rule parameters only when it reaches
the rule. If a wildcard parameter has an invalid format, Oxwire rejects the
field instead of raising Laravel's formatting exception.

When you register a deferred rule with `field_with_paths`, supply its
`DeferredRuleKind` after the message name. Use `Bail` for `Rule::bail()`,
`Implicit` for native implicit rules such as `Rule::required_with`, and
`Ordinary` for others such as `Rule::same`. The kind must stay in the same
category across wildcard expansions. The validator uses it to check when to
stop without running factories for rules it has not reached. The message name
only selects or tags an error. Rules declared with attributes already supply
this metadata from the native constructor.

Use `cx.add_error` to add an error, `cx.get_error_bag()` to inspect the bag,
`cx.set_error_bag(bag)` to replace it, and `cx.reset_validation()` to clear
it. Pass specific paths or wildcard patterns to `cx.reset_error_bag` or
`cx.reset_validation_fields` to preserve unrelated messages. The client
exposes persisted property errors through `$wire.$errors`.

## Migrate manual rules and stored builders

If you implemented `Rules` by hand, replace the hidden `__rules` and
`__tagged_rules` methods with `definitions() -> ValidationRules`. Return
named rules with `ValidationRules::new().field("title", [("required",
Rule::required())])`. Oxwire selects fields and tags errors from those
definitions. Types deriving `Rules` need no change. If an explicit check
previously used plain JSON, pass a named struct deriving `Serialize` and
`Rules`. The struct does not need to declare any rules for an explicit check.

Keyed array rules made with `Rule::allowed_keys` follow Laravel's
`array:a,b` behavior. Literal dots and asterisks in submitted keys are escaped
internally by Laravel before checking the allowlist. For example, an
allowlist of `["name.first"]` does not permit the literal key `name.first`.
Conditional validation messages support the case variants used by Laravel,
such as `:other`, `:Other`, and `:OTHER` in a `required_if` message.

Validation builders borrow their input until you await or drop them. Bind
temporary inputs to a local before storing a builder. If you need to modify
state first, make the change before building the check, or await the check
before mutating the borrowed value.

```rust,ignore
let input = make_form();
let check = cx.validate(&input).prefix("form");
let validated = check.await?;
```
