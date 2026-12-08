<div>
@foreach ([false, true] as $pending)
<livewire:morph-oracle-slot-receiver :defer="$pending" :key="$pending ? 'absent-lazy' : 'absent'" />
<livewire:morph-oracle-slot-receiver :defer="$pending" :key="$pending ? 'empty-lazy' : 'empty'">{{ '' }}</livewire:morph-oracle-slot-receiver>
<livewire:morph-oracle-slot-receiver :defer="$pending" :key="$pending ? 'paired-lazy' : 'paired'"></livewire:morph-oracle-slot-receiver>
<livewire:morph-oracle-slot-receiver :defer="$pending" :key="$pending ? 'spaces-lazy' : 'spaces'">   </livewire:morph-oracle-slot-receiver>
<livewire:morph-oracle-slot-receiver :defer="$pending" :key="$pending ? 'newline-lazy' : 'newline'">
</livewire:morph-oracle-slot-receiver>
<livewire:morph-oracle-slot-receiver :defer="$pending" :key="$pending ? 'nbsp-lazy' : 'nbsp'"> </livewire:morph-oracle-slot-receiver>
<livewire:morph-oracle-slot-receiver :defer="$pending" :key="$pending ? 'padded-lazy' : 'padded'">  text  </livewire:morph-oracle-slot-receiver>
<livewire:morph-oracle-slot-receiver :defer="$pending" :key="$pending ? 'mixed-lazy' : 'mixed'">  A<livewire:slot name="slot">S</livewire:slot>
   <livewire:slot name="caption">C</livewire:slot> B  </livewire:morph-oracle-slot-receiver>
<livewire:morph-oracle-slot-receiver :defer="$pending" :key="$pending ? 'duplicate-lazy' : 'duplicate'"><livewire:slot name="caption">first</livewire:slot><livewire:slot name="caption">later</livewire:slot>D</livewire:morph-oracle-slot-receiver>
@php($target = 'morph-oracle-slot-receiver')
<livewire:dynamic-component :component="$target" :defer="$pending" :key="$pending ? 'dynamic-text-lazy' : 'dynamic-text'">  text  </livewire:dynamic-component>
<livewire:dynamic-component :component="$target" :defer="$pending" :key="$pending ? 'dynamic-empty-lazy' : 'dynamic-empty'"></livewire:dynamic-component>
<livewire:dynamic-component :component="$target" :defer="$pending" :key="$pending ? 'dynamic-absent-lazy' : 'dynamic-absent'" />
@endforeach
</div>
