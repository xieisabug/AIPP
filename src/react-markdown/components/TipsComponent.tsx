import React from "react";
import { Info } from "lucide-react";

interface TipsComponentProps {
    text: string;
}

const TipsComponent: React.FC<TipsComponentProps> = ({ text }) => {
    return (
        <div className="border border-border p-2.5 rounded bg-muted">
            <Info className="inline-block mr-1" size={16} /> {text}
        </div>
    );
};

export default TipsComponent;
