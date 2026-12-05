<div>
    <label for="count">{{ $label }}</label>
    <input id="count" type="text" wire:model.live="count">
    <button type="button" wire:click="increment">Increment</button>
    <output id="result">{{ $count }}</output>
    @if ($count > 0)
        <span id="positive">Positive</span>
    @endif
</div>
