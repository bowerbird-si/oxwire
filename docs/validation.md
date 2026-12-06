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
`validate_only_with` to supply explicit rules instead. For a one-off check,
`with_validator` can attach an `after` callback to the next validator.
`data_overrides` overlays temporary inputs without changing component state.

Use `cx.add_error` to add an error, `cx.get_error_bag()` to inspect the bag,
`cx.set_error_bag(bag)` to replace it, and `cx.reset_validation()` to clear
it. Pass specific paths or wildcard patterns to `cx.reset_error_bag` or
`cx.reset_validation_fields` to preserve unrelated messages. The client
exposes persisted property errors through `$wire.$errors`.
