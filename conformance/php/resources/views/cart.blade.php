<div>
    <button id="add" type="button" wire:click="add">Add</button>
    <button id="renew" type="button" wire:click="renew">Renew</button>
    <button id="clear" type="button" wire:click="clear">Clear</button>
    <output id="result">{{ $this->quantity }}|{{ $this->total }}|{{ $this->total }}|{{ $this->pinned }}|{{ $this->shared }}</output>
</div>
