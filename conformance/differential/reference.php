<?php

declare(strict_types=1);

require __DIR__ . '/../php/vendor/autoload.php';

use GraphQL\Deferred;
use GraphQL\GraphQL;
use GraphQL\Utils\BuildSchema;
use GraphQL\Utils\SchemaPrinter;

while ($line = fgets(STDIN)) {
    $case = json_decode($line, true, flags: JSON_THROW_ON_ERROR);
    $schema = BuildSchema::build($case['schema']);
    $root = $case['root'] + [
        'echo' => static fn ($root, $args) => $args['filter']['key'],
        'delayed' => static fn () => new Deferred(static fn () => 'later'),
        'fail' => static fn () => throw new RuntimeException('private'),
    ];
    if (isset($case['row'])) {
        $type = $schema->getType($case['row']);
        $type->getField('guarded')->resolveFn = static fn ($row) => $row['allowed'] ? $row['value'] : null;
        $type->getField('deferred')->resolveFn = static fn ($row) => new Deferred(static fn () => $row['value']);
        $type->getField('echo')->resolveFn = static fn ($row, $args) => $args['n'];
    }
    $rules = null;
    if (isset($case['limit'])) {
        $field = $schema->getQueryType()->getField('list');
        $field->complexityFn = static fn ($child, $args) => $child + $args['first'] + $args['p']['first'];
        $field->resolveFn = static fn ($root, $args) => $args['first'] + $args['p']['first'];
        $rule = new \GraphQL\Validator\Rules\QueryComplexity($case['limit']);
        $rule->setRawVariableValues($case['variables']);
        $rules = [$rule];
    }
    $result = GraphQL::executeQuery($schema, $case['query'], $root, null, $case['variables'], null, null, $rules);
    $meta = GraphQL::executeQuery($schema, $case['intro']);
    echo json_encode([$result->toArray(), SchemaPrinter::doPrint($schema), $meta->toArray()],
        JSON_THROW_ON_ERROR | JSON_UNESCAPED_UNICODE | JSON_UNESCAPED_SLASHES), "\n";
}
