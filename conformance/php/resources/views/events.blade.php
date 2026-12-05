<div>
    <p id="count">{{ $count }}</p>
    <button id="publish" wire:click="publish">Publish</button>
    <button id="target" wire:click="targeted">Target</button>
    <button id="ref" wire:click="reference">Ref</button>
    <button id="el" wire:click="element">Element</button>
    <button id="ping" wire:click="ping">Ping</button>
    <span id="sink" wire:ref="sink" x-on:ping="$wire.ping()"></span>
    <livewire:event-receiver :key="'receiver'" @saved="$refresh" />
</div>
