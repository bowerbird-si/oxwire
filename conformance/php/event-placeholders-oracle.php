<?php

require __DIR__.'/vendor/autoload.php';

use Livewire\Component;
use Livewire\Features\SupportEvents\SupportEvents;

$component = new class extends Component {
    public ?bool $unavailable = null;
    public bool $disabled = false;
    public array $entries = [null];
    public \Illuminate\Support\Collection $collection;
    public array|object $dynamic;
    public object $nested;
    public object $object;

    public function __construct()
    {
        $this->collection = collect([null]);
        $this->dynamic = [null];
        $this->nested = (object) ['items' => [null]];
        $this->object = (object) [null];
    }
};

$results = [];
foreach ([
    'false_property' => 'optional.{disabled}',
    'null_entry' => 'entry.{entries.0}',
    'null_property' => 'optional.{unavailable}',
    'missing_entry' => 'entry.{entries.1}',
    'null_collection_entry' => 'collection.{collection.0}',
    'null_dynamic_array_entry' => 'dynamic.{dynamic.0}',
    'null_nested_array_entry' => 'nested.{nested.items.0}',
    'null_dynamic_object_property' => 'dynamic.{object.0}',
] as $case => $pattern) {
    try {
        $results[$case] = SupportEvents::replaceDynamicPlaceholders($pattern, $component);
    } catch (Exception $error) {
        if (! str_starts_with($error->getMessage(), 'Unable to evaluate dynamic event name placeholder:')) {
            throw $error;
        }
        $results[$case] = null;
    }
}

echo json_encode($results, JSON_PRETTY_PRINT | JSON_THROW_ON_ERROR), "\n";
