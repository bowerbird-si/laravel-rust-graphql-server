<?php

declare(strict_types=1);

require __DIR__ . '/../php/vendor/autoload.php';

use GraphQL\Deferred;
use GraphQL\GraphQL;
use GraphQL\Utils\BuildSchema;

$schema = BuildSchema::build('type Query { rows: [[Row!]!]! } type Row { value: Int! }');
$pending = 0;
$flushes = [];
$schema->getType('Row')->getField('value')->resolveFn = static function ($row) use (&$pending, &$flushes) {
    ++$pending;
    return new Deferred(static function () use ($row, &$pending, &$flushes) {
        if ($pending) {
            $flushes[] = $pending;
            $pending = 0;
        }
        return $row['n'];
    });
};
$root = ['rows' => [[['n' => 1], ['n' => 2]], [['n' => 3]]]];
$result = GraphQL::executeQuery($schema, '{ rows { value } }', $root);
echo json_encode([$flushes, $result->toArray()], JSON_THROW_ON_ERROR), "\n";
