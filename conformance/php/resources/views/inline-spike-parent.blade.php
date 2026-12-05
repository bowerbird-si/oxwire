<main>
@section('discarded')
@if(!$swapped)<livewire:inline-spike-child wire:key="discarded" label="discarded" :mode="$mode" />@endif
@endsection
@section('visible')
<livewire:inline-spike-child wire:key="keep" label="keep" :mode="$mode" />
@if($swapped)<livewire:inline-spike-child wire:key="fresh" label="fresh" :mode="$mode" />@endif
@endsection
<div id="capture">@yield('visible')</div>
@if($mode === 'capture')<aside>@yield('child-capture', 'fallback')</aside>@endif
</main>
