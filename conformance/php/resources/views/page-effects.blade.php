<section>
    <div id="client-expressions" data-lookup="@this" data-binding="@entangle('profile.name').live"></div>
    <button id="change" wire:click="change">Change</button>
    <output id="message">{{ $profile->name }}</output>
    <div x-data>
        @teleport('#teleport-target')<b id="teleported">Teleported</b>@endteleport</div>
</section><?php ob_start(); foreach ([1, 2] as $number): ?>@script<script>document.querySelector('#script-effect').textContent = 'captured {{ $number }}'</script>@endscript<?php /* no output */ ?>@assets<style id="loop-asset">#message { color: rgb(1, {{ $number }}, 3) }</style>@endassets<?php endforeach; ob_end_clean(); ?>