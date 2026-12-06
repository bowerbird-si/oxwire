<div>
    <input id="repeat" wire:model.live="form.repeat">
    <button id="save" type="button" wire:click="save">Save</button>
    <button id="clear" type="button" wire:click="clear">Clear errors</button>
    <output id="trace">{{ $validationTrace }}</output>
    <output id="saved">{{ $saved }}</output>
    <output id="error">@error('form.repeat'){{ $message }}@enderror</output>
</div>
