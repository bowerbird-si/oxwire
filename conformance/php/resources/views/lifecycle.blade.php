<div>
    <h1>{{ $heading }}</h1>
    <input id="first" wire:model="first">
    <input id="title" wire:model="form.title">
    <button type="button" wire:click="save">Save</button>
    <output id="trace">{{ $trace }}</output>
</div>
