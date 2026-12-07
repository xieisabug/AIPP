import React from 'react';
import { CheckCircle2, Circle, CircleMinus, Loader2 } from 'lucide-react';
import { TodoItem } from './types';
import { cn } from '@/utils/utils';

interface TodoListProps {
    todos: TodoItem[];
    className?: string;
}

const TodoStatusIcon: React.FC<{ status: TodoItem['status'] }> = ({ status }) => {
    switch (status) {
        case 'completed':
            return <CheckCircle2 className="h-4 w-4 text-primary flex-shrink-0" />;
        case 'cancelled':
            return <CircleMinus role="img" aria-label="已取消" className="h-4 w-4 text-muted-foreground flex-shrink-0" />;
        case 'in_progress':
            return <Loader2 className="h-4 w-4 text-primary animate-spin flex-shrink-0" />;
        case 'pending':
        default:
            return <Circle className="h-4 w-4 text-muted-foreground flex-shrink-0" />;
    }
};

const Plan: React.FC<TodoListProps> = ({ todos, className }) => {
    if (todos.length === 0) {
        return (
            <div className={cn("p-3 text-sm text-muted-foreground text-center", className)}>
                暂无规划
            </div>
        );
    }

    // Calculate progress
    const completed = todos.filter(t => t.status === 'completed').length;
    const total = todos.filter(t => t.status !== 'cancelled').length;
    const progressPercent = total > 0 ? Math.round((completed / total) * 100) : 0;

    return (
        <div className={cn("flex flex-col gap-2", className)}>
            {/* Progress bar */}
            <div className="flex items-center gap-2 px-3 pt-2">
                <div className="flex-1 h-1.5 bg-muted rounded-full overflow-hidden">
                    <div 
                        className="h-full bg-primary transition-all duration-300"
                        style={{ width: `${progressPercent}%` }}
                    />
                </div>
                <span className="text-xs text-muted-foreground whitespace-nowrap">
                    {completed}/{total}
                </span>
            </div>

            {/* Todo items */}
            <div className="flex flex-col gap-1 px-2 pb-2">
                {todos.map((todo, index) => (
                    <div 
                        key={index}
                        className={cn(
                            "flex items-start gap-2 p-2 rounded-md transition-colors",
                            "hover:bg-muted/50",
                            todo.status === 'in_progress' && "bg-primary/5 dark:bg-primary/10"
                        )}
                    >
                        <TodoStatusIcon status={todo.status} />
                        <div className="flex-1 min-w-0">
                            <p className={cn(
                                "text-sm leading-tight",
                                (todo.status === 'completed' || todo.status === 'cancelled') && "line-through text-muted-foreground"
                            )}>
                                {todo.content}
                            </p>
                            {todo.status === 'in_progress' && todo.activeForm && (
                                <p className="text-xs text-primary mt-0.5">
                                    {todo.activeForm}
                                </p>
                            )}
                        </div>
                    </div>
                ))}
            </div>
        </div>
    );
};

function TodoList({ todos, className }: TodoListProps) {
    if (!todos.some(todo => todo.owner)) return <Plan todos={todos} className={className} />;
    const groups = new Map<number | undefined, TodoItem[]>();
    for (const todo of todos) {
        const key = todo.owner?.id;
        const group = groups.get(key);
        if (group) group.push(todo);
        else groups.set(key, [todo]);
    }
    return <div className={className}>{Array.from(groups, ([id, items]) => <div key={id ?? "unassigned"}>
        {items[0].owner && <div className="px-3 pt-2 text-xs text-muted-foreground">{items[0].owner.name}</div>}
        <Plan todos={items} />
    </div>)}</div>;
}

export default React.memo(TodoList);
