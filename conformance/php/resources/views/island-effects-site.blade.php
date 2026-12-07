<p id="{{ $side }}">{{ $side }}:{{ $count }}</p>
@script
<script>document.querySelector('#script-runs').append('initial-{{ $side }};')</script>
@endscript
@assets
<style id="fixture-initial-css">#{{ $side }} { color: rgb(1, 2, 3) }</style>
@endassets
@if($count > 0)
@script
<script>document.querySelector('#script-runs').append('update-{{ $side }}-{{ $count }};')</script>
@endscript
@assets
<style id="fixture-island-css">#{{ $side }} { color: rgb({{ 3 + $count }}, 5, 6) }</style>
@endassets
@endif
