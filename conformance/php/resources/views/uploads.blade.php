<div>
    <input id="photo" type="file" wire:model="photo">
    <input id="photos" type="file" wire:model="photos" multiple>
    <button id="commit" wire:click="$refresh">Refresh</button>
    <output id="uploaded">{{ $uploaded }}</output>
</div>
