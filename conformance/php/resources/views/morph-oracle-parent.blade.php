<div>
<output id="structure">@if($changed)<b>new</b>@else<b>old</b>@endif @foreach([1, 2] as $i)<i wire:key="row-{{ $i }}">{{ $i }}</i>@endforeach @switch((int) $changed)@case(1)<u>B</u>@break @default<u>A</u>@endswitch</output>
<livewire:morph-oracle-child data-label="from-tag" wire:model.live.debounce="query" wire:key="eager"><livewire:slot name="caption">@if(true)<strong>{{ $changed ? 'new' : 'old' }}</strong>@endif</livewire:slot>@if(true)<em>{{ $changed ? 'new' : 'old' }}</em>@endif</livewire:morph-oracle-child>
<livewire:morph-oracle-lazy defer wire:key="lazy">@if(true)<em>lazy</em>@endif</livewire:morph-oracle-lazy>
@island('probe')<output id="island-probe">@if(true){!! $trusted !!}@endif</output>@endisland
<output id="pagination-probe">{{ $rows->links('morph-oracle-links') }}</output>
</div>
