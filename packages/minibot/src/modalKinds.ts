export type MinibotModalDefs = {
  confirm: {
    props: { title: string; body: string; yes: string; danger?: boolean };
    result: true;
    data: undefined;
  };
  "edit-text": {
    props: { title: string; value: string; placeholder: string; yes: string };
    result: string;
    data: undefined;
  };
  choice: {
    props: {
      title: string;
      options: readonly string[];
      notes?: readonly string[];
      selected: string;
    };
    result: string;
    data: undefined;
  };
  time: {
    props: { title: string; value: string };
    result: string;
    data: undefined;
  };
};
