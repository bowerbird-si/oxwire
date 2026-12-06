<div>
<button id="increment" wire:click="increment">{{ $count }}</button>
@island(name: 'eager', with: ['label' => 'Eager'])
<p id="eager">{{ $label }}:{{ $count }}</p>
@island()<p id="nested" wire:click="increment">Nested:{{ $count }}</p>@endisland
@endisland
@island(name: 'always', always: true)<p id="always">Always:{{ $count }}</p>@endisland
@island(name: 'skip', skip: true)@placeholder<p id="placeholder">Placeholder</p>@endplaceholder
<p id="skipped">Skipped:{{ $count }}</p>
@endisland
<button id="append" wire:click="increment" wire:island.append="items">Append</button>
<button id="prepend" wire:click="increment" wire:island.prepend="items">Prepend</button>
<button id="explicit" wire:click="explicit">Explicit</button>
<button id="stream" wire:click="stream_items">Stream</button>
<button id="unknown" wire:click="increment" wire:island="missing">Unknown</button>
<button id="start-poll" wire:click="start_poll" wire:island="poll">Start poll</button>
<ul id="items">@island(name: 'items')<li>{{ $count }}</li>@endisland</ul>
@island(name: 'defer', defer: true)@placeholder<p>Deferred placeholder</p>@endplaceholder
<p id="deferred">Deferred:{{ $count }}</p>
@endisland
@island(name: 'poll')
<p wire:poll.visible.750ms="tick" style="display: {{ $pollDisplay }}">Polling</p>
<p id="polled">Polled:{{ $count }}</p>
@endisland
<div style="height: 200vh"></div>
@island(name: 'lazy', lazy: true)@placeholder<p id="lazy-placeholder">Lazy placeholder</p>@endplaceholder
<p id="loaded">Lazy:{{ $count }}</p>
@island(name: 'on-demand')<p id="on-demand" wire:click="increment">On demand:{{ $count }}</p>@endisland
@endisland
</div>
