<div>
    <input id="filter" wire:model="filter">
    <input id="group" wire:model="group">
    <input id="sort" wire:model="sort">
    <input id="direction" wire:model="direction">
    <button type="button" wire:click="save">Save</button>
    <output id="result">{{ $filter }}|{{ $optional }}|{{ $group }}|{{ $sort }}|{{ $direction }}</output>
</div>
