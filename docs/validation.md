# Validation and forms

Derive validation rules on a component or a nested form and validate it before using the browser's input.

A form is a normal Rust struct. Derive `Serialize`, `Deserialize`,
`Wire` and `oxwire::Rules`. Add field rules such as
`#[rules(required, max_length(120))]`. Use `message(required, "Enter a task.")`
to replace the rule's message. Give the component a `form` field of that
type.

```blade
<form wire:submit="add">
    <label>New task <input wire:model="form.title"></label>
    <button>Add</button>
    <!--[if BLOCK]><![endif]-->
    @error('form.title')
        <p>{{ message }}</p>
    @enderror
    <!--[if ENDBLOCK]><![endif]-->
</form>
```

In `add`, call `cx.validate(&self.form).prefix("form").await?` before
writing anything. The prefix makes the error path `form.title`, the same
path the input binds. Without a prefix, the error is on `title`.
The demo uses that rule and appends the title only after validation passes.

Use `cx.validate_only` to check one field. Mark a rule `live` to validate
when the browser sends a matching update. Pair it with a client modifier
such as `wire:model.live` if you want validation while typing.
Use `cx.add_error` for a custom error, `cx.errors()` to inspect the bag,
and `cx.reset_validation()` to clear it. The client also exposes errors
through `$wire.$errors`.
