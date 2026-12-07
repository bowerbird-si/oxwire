<div>
<button id="advance" wire:click="advance">Advance islands</button>
@island(name: 'left')
@include('island-effects-site', ['side' => 'left'])
@endisland
@island(name: 'right')
@include('island-effects-site', ['side' => 'right'])
@endisland
</div>
